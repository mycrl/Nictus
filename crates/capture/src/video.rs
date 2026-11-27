use std::{
    any::Any,
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use convert::Converter;
use windows::{
    Win32::Graphics::{
        Direct3D11::{
            D3D11_BIND_RENDER_TARGET,
            D3D11_BIND_SHADER_RESOURCE,
            D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX,
            D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
            D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_DEFAULT,
            ID3D11Device,
            ID3D11DeviceContext,
            ID3D11Texture2D,
        },
        Dxgi::{
            Common::{
                DXGI_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_NV12,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_SAMPLE_DESC,
            },
            IDXGIKeyedMutex,
        },
    },
    core::Interface,
};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat,
        CursorCaptureSettings,
        DirtyRegionSettings,
        DrawBorderSettings,
        MinimumUpdateIntervalSettings,
        SecondaryWindowSettings,
        Settings,
    },
};

use crate::{CaptureError, Result};

const EARLY_FRAME_TOLERANCE: Duration = Duration::from_micros(500);
const MAX_OUTPUT_FPS: f64 = 1_000.0;

/// Stable handle for one monitor returned by [`list_monitors`].
#[derive(Clone, Copy, Debug)]
pub struct MonitorId {
    monitor: Monitor,
}

impl MonitorId {
    pub(crate) fn raw_hmonitor(&self) -> *mut std::ffi::c_void {
        self.monitor.as_raw_hmonitor()
    }
}

impl PartialEq for MonitorId {
    fn eq(&self, other: &Self) -> bool {
        self.raw_hmonitor() == other.raw_hmonitor()
    }
}

impl Eq for MonitorId {}

/// Metadata for one active display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Opaque monitor handle accepted by [`Capture::new`].
    pub id: MonitorId,
    /// One-based position in the enumeration returned by Windows.
    pub index: usize,
    /// Friendly monitor name, or the GDI device name when unavailable.
    pub name: String,
    /// GDI device name, for example `\\.\DISPLAY1`.
    pub device_name: String,
    /// Current horizontal resolution.
    pub width: u32,
    /// Current vertical resolution.
    pub height: u32,
    /// Current display refresh rate.
    pub refresh_rate: u32,
    /// Whether this is the primary display.
    pub primary: bool,
}

/// Lists every active display.
pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let primary = Monitor::primary().ok();
    let monitors = Monitor::enumerate()?;

    monitors
        .into_iter()
        .enumerate()
        .map(|(index, monitor)| {
            let device_name = monitor.device_name()?;
            let name = monitor.name().unwrap_or_else(|_| device_name.clone());

            Ok(MonitorInfo {
                id: MonitorId { monitor },
                index: index + 1,
                name,
                device_name,
                width: monitor.width()?,
                height: monitor.height()?,
                refresh_rate: monitor.refresh_rate()?,
                primary: primary == Some(monitor),
            })
        })
        .collect()
}

/// Pixel format delivered by the capture worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturedPixelFormat {
    /// 8-bit BGRA.
    Bgra8,
    /// 8-bit RGBA.
    Rgba8,
    /// 8-bit semi-planar NV12.
    Nv12,
}

impl CapturedPixelFormat {
    fn dxgi_format(self) -> DXGI_FORMAT {
        match self {
            Self::Bgra8 => DXGI_FORMAT_B8G8R8A8_UNORM,
            Self::Rgba8 => DXGI_FORMAT_R8G8B8A8_UNORM,
            Self::Nv12 => DXGI_FORMAT_NV12,
        }
    }
}

/// Scaling behavior used when converted output size differs from the source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScalingMode {
    /// Scale the complete source into the complete target frame.
    #[default]
    Stretch,
}

/// Converted video output requested by a capture consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoOutput {
    /// Target width in pixels.
    pub width: u32,
    /// Target height in pixels.
    pub height: u32,
    /// Target pixel format.
    pub format: CapturedPixelFormat,
    /// Scaling behavior.
    pub scaling: ScalingMode,
    /// Create an NT-handle keyed-mutex texture for cross-device GPU sharing.
    pub shared: bool,
}

impl VideoOutput {
    /// Validates dimensions and format-specific constraints.
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(CaptureError::Conversion(
                "output dimensions must be positive".to_owned(),
            ));
        }

        if self.format == CapturedPixelFormat::Nv12
            && (!self.width.is_multiple_of(2) || !self.height.is_multiple_of(2))
        {
            return Err(CaptureError::Conversion(
                "NV12 output dimensions must be even".to_owned(),
            ));
        }

        match self.scaling {
            ScalingMode::Stretch => {}
        }

        Ok(())
    }
}

/// Video output mode for a capture session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureOutput {
    /// Deliver the original Windows Graphics Capture texture.
    #[default]
    Native,
    /// GPU-convert and scale each frame before invoking the sink.
    Converted(VideoOutput),
}

/// One captured display texture.
///
/// Native references are valid only for the duration of
/// [`FrameSink::on_frame`]. Converted frames can be retained with
/// [`CapturedFrame::retain`] and safely used asynchronously.
pub struct CapturedFrame<'a> {
    texture: &'a ID3D11Texture2D,
    device: &'a ID3D11Device,
    device_context: &'a ID3D11DeviceContext,
    keyed_mutex: Option<&'a IDXGIKeyedMutex>,
    width: u32,
    height: u32,
    dxgi_format: u32,
    pixel_format: CapturedPixelFormat,
    timestamp: Duration,
    lease: Option<FrameLease>,
    retained: Cell<bool>,
}

impl CapturedFrame<'_> {
    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Capture timestamp relative to the Windows Graphics Capture clock.
    pub fn timestamp(&self) -> Duration {
        self.timestamp
    }

    /// Pixel format selected by this crate.
    pub fn pixel_format(&self) -> CapturedPixelFormat {
        self.pixel_format
    }

    /// Raw DXGI format value.
    pub fn dxgi_format(&self) -> u32 {
        self.dxgi_format
    }

    /// Captured D3D11 texture, without a CPU copy.
    pub fn texture(&self) -> &ID3D11Texture2D {
        self.texture
    }

    /// Raw `ID3D11Texture2D` pointer for native-frame FFI.
    pub fn texture_raw(&self) -> *mut std::ffi::c_void {
        self.texture.as_raw()
    }

    /// D3D11 device that owns the texture.
    pub fn device(&self) -> &ID3D11Device {
        self.device
    }

    /// Raw `ID3D11Device` pointer for native-frame FFI.
    pub fn device_raw(&self) -> *mut std::ffi::c_void {
        self.device.as_raw()
    }

    /// D3D11 immediate context used by the capture worker.
    pub fn device_context(&self) -> &ID3D11DeviceContext {
        self.device_context
    }

    /// Retains the output slot for asynchronous use after the callback returns.
    ///
    /// Returns `None` for native Windows Graphics Capture frames because those
    /// textures are only valid during the callback.
    pub fn retain(&self) -> Option<FrameLease> {
        let lease = self.lease.clone()?;
        self.retained.set(true);
        Some(lease)
    }

    /// Resets a shared output texture when a consumer rejects a retained frame.
    ///
    /// Call this before dropping the corresponding [`FrameLease`] when the
    /// downstream consumer did not take ownership of the keyed mutex.
    pub fn discard_shared(&self) {
        if let Some(mutex) = self.keyed_mutex {
            unsafe {
                let _ = mutex.AcquireSync(1, u32::MAX);
                let _ = mutex.ReleaseSync(0);
            }
        }
    }
}

impl Drop for CapturedFrame<'_> {
    fn drop(&mut self) {
        if !self.retained.get() && self.lease.is_some() {
            self.discard_shared();
        }
    }
}

impl<'a> CapturedFrame<'a> {
    fn from_native(frame: &'a mut Frame<'_>, timestamp: Duration) -> Self {
        Self {
            texture: frame.as_raw_texture(),
            device: frame.device(),
            device_context: frame.device_context(),
            keyed_mutex: None,
            width: frame.width(),
            height: frame.height(),
            dxgi_format: frame.desc().Format.0 as u32,
            pixel_format: CapturedPixelFormat::Bgra8,
            timestamp,
            lease: None,
            retained: Cell::new(false),
        }
    }
}

/// Keeps one converted output texture slot from being reused.
///
/// The slot is returned to the capture pool when the last clone is dropped.
#[derive(Clone)]
pub struct FrameLease {
    _reference: Arc<SlotReference>,
}

struct SlotReference {
    available: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for SlotReference {
    fn drop(&mut self) {
        self.available.store(true, Ordering::Release);
    }
}

/// Receives captured frames directly from the Windows capture thread.
///
/// `on_frame` must return quickly and must not block. It is called without an
/// intermediate frame queue to keep latency bounded. A converted frame must be
/// retained before it outlives the callback.
pub trait FrameSink: Send + Sync + 'static {
    /// Handles one captured frame.
    fn on_frame(&self, frame: &CapturedFrame<'_>);
}

impl<T> FrameSink for Arc<T>
where
    T: FrameSink + ?Sized,
{
    fn on_frame(&self, frame: &CapturedFrame<'_>) {
        (**self).on_frame(frame);
    }
}

/// A display capture session.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use capture::{Capture, CapturedFrame, FrameSink, list_monitors};
///
/// struct Sink;
///
/// impl FrameSink for Sink {
///     fn on_frame(&self, frame: &CapturedFrame<'_>) {
///         let _texture = frame.texture();
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let monitor = list_monitors()?.into_iter().next().ok_or("no monitor")?;
/// let mut capture = Capture::new(monitor.id, Arc::new(Sink), 60.0)?;
/// capture.start()?;
/// capture.set_output_fps(30.0)?;
/// capture.stop()?;
/// # Ok(())
/// # }
/// ```
pub struct Capture {
    monitor: MonitorId,
    sink: Arc<dyn FrameSink>,
    rate: Arc<RateControl>,
    cursor: bool,
    draw_border: bool,
    output: CaptureOutput,
    control: Option<CaptureControl<CaptureHandler, CaptureHandlerError>>,
}

/// Options for a display capture session.
#[derive(Clone, Copy, Debug)]
pub struct CaptureOptions {
    /// Maximum output callback rate.
    pub output_fps: f64,
    /// Include the Windows cursor in captured frames.
    pub cursor: bool,
    /// Draw the Windows Graphics Capture border when the OS allows it.
    pub draw_border: bool,
    /// Native or converted video output.
    pub output: CaptureOutput,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            output_fps: 60.0,
            cursor: true,
            draw_border: false,
            output: CaptureOutput::Native,
        }
    }
}

impl Capture {
    /// Creates a paused capture session for one monitor.
    ///
    /// `output_fps` is a maximum callback rate. Windows Graphics Capture
    /// remains change-driven, so the actual rate can be lower when the display
    /// does not update.
    pub fn new<S>(monitor: MonitorId, sink: S, output_fps: f64) -> Result<Self>
    where
        S: FrameSink,
    {
        Self::new_with_options(
            monitor,
            sink,
            CaptureOptions {
                output_fps,
                ..CaptureOptions::default()
            },
        )
    }

    /// Creates a paused capture session with explicit capture options.
    pub fn new_with_options<S>(monitor: MonitorId, sink: S, options: CaptureOptions) -> Result<Self>
    where
        S: FrameSink,
    {
        Ok(Self {
            monitor,
            sink: Arc::new(sink),
            rate: Arc::new(RateControl::new(options.output_fps)?),
            cursor: options.cursor,
            draw_border: options.draw_border,
            output: options.output,
            control: None,
        })
    }

    /// Starts capture on a dedicated Windows Graphics Capture thread.
    pub fn start(&mut self) -> Result<()> {
        if self.is_running() {
            return Err(CaptureError::AlreadyRunning);
        }

        // Join a worker that ended because the monitor was disconnected or a
        // sink failed before starting a new session.
        self.stop()?;

        let flags = HandlerFlags {
            sink: self.sink.clone(),
            rate: self.rate.clone(),
            output: self.output,
        };

        let settings = Settings::new(
            self.monitor.monitor,
            if self.cursor {
                CursorCaptureSettings::WithCursor
            } else {
                CursorCaptureSettings::WithoutCursor
            },
            if self.draw_border {
                DrawBorderSettings::WithBorder
            } else {
                DrawBorderSettings::WithoutBorder
            },
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            flags,
        );

        let control = CaptureHandler::start_free_threaded(settings)
            .map_err(|error| CaptureError::Start(error.to_string()))?;

        self.control = Some(control);
        Ok(())
    }

    /// Stops capture and waits for the capture thread to exit.
    pub fn stop(&mut self) -> Result<()> {
        let Some(control) = self.control.take() else {
            return Ok(());
        };

        control
            .stop()
            .map_err(|error| CaptureError::Stop(error.to_string()))
    }

    /// Stops capture and consumes the session.
    pub fn close(mut self) -> Result<()> {
        self.stop()
    }

    /// Changes the maximum output FPS for the running session.
    ///
    /// The next captured frame can be delivered immediately. Excess frames are
    /// dropped before the sink and are never queued.
    pub fn set_output_fps(&self, output_fps: f64) -> Result<()> {
        self.rate.set_fps(output_fps)
    }

    /// Returns the configured maximum output FPS.
    pub fn output_fps(&self) -> f64 {
        self.rate.output_fps()
    }

    /// Returns whether the capture worker is currently running.
    pub fn is_running(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| !control.is_finished())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct HandlerFlags {
    sink: Arc<dyn FrameSink>,
    rate: Arc<RateControl>,
    output: CaptureOutput,
}

struct CaptureHandler {
    sink: Arc<dyn FrameSink>,
    rate: Arc<RateControl>,
    limiter: FrameLimiter,
    output: CaptureOutput,
    conversion: Option<ConversionState>,
}

impl GraphicsCaptureApiHandler for CaptureHandler {
    type Flags = HandlerFlags;
    type Error = CaptureHandlerError;

    fn new(context: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            sink: context.flags.sink,
            rate: context.flags.rate,
            limiter: FrameLimiter::default(),
            output: context.flags.output,
            conversion: None,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame<'_>,
        _capture_control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        if !self.limiter.should_emit(&self.rate, Instant::now()) {
            return Ok(());
        }

        let timestamp = duration_from_ticks(frame.timestamp()?.Duration);
        let sink = self.sink.clone();
        let captured = match self.output {
            CaptureOutput::Native => CapturedFrame::from_native(frame, timestamp),
            CaptureOutput::Converted(output) => {
                if self.conversion.is_none() {
                    self.conversion = Some(
                        ConversionState::new(frame.device(), output)
                            .map_err(|error| CaptureHandlerError::Conversion(error.to_string()))?,
                    );
                }

                let Some(captured) = self
                    .conversion
                    .as_mut()
                    .expect("conversion state was initialized")
                    .convert(frame, timestamp)
                    .map_err(|error| CaptureHandlerError::Conversion(error.to_string()))?
                else {
                    return Ok(());
                };

                captured
            }
        };

        match catch_unwind(AssertUnwindSafe(|| sink.on_frame(&captured))) {
            Ok(()) => Ok(()),
            Err(payload) => Err(CaptureHandlerError::SinkPanicked(panic_message(
                payload.as_ref(),
            ))),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum CaptureHandlerError {
    #[error("frame sink panicked: {0}")]
    SinkPanicked(String),

    #[error("failed to read capture timestamp: {0}")]
    Timestamp(#[from] windows::core::Error),

    #[error("video conversion failed: {0}")]
    Conversion(String),
}

const TEXTURE_POOL_SIZE: usize = 8;

struct ConversionState {
    converter: Converter,
    slots: Vec<OutputSlot>,
    output: VideoOutput,
    exhausted: bool,
}

struct OutputSlot {
    texture: ID3D11Texture2D,
    keyed_mutex: Option<IDXGIKeyedMutex>,
    available: Arc<std::sync::atomic::AtomicBool>,
}

impl ConversionState {
    fn new(device: &ID3D11Device, output: VideoOutput) -> Result<Self> {
        output.validate()?;

        let converter =
            Converter::new(device).map_err(|error| CaptureError::Conversion(error.to_string()))?;

        let slots = (0..TEXTURE_POOL_SIZE)
            .map(|_| OutputSlot::new(device, output))
            .collect::<Result<Vec<_>>>()?;

        Ok(Self {
            converter,
            slots,
            output,
            exhausted: false,
        })
    }

    fn convert<'a>(
        &'a mut self,
        frame: &'a mut Frame<'_>,
        timestamp: Duration,
    ) -> Result<Option<CapturedFrame<'a>>> {
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| slot.available.swap(false, Ordering::AcqRel))
        else {
            if !self.exhausted {
                tracing::warn!("video conversion texture pool exhausted; dropping frames");
                self.exhausted = true;
            }

            return Ok(None);
        };

        self.exhausted = false;

        if let Some(mutex) = &slot.keyed_mutex {
            unsafe {
                mutex
                    .AcquireSync(0, u32::MAX)
                    .map_err(|error| CaptureError::Conversion(error.to_string()))?;
            }
        }

        if let Err(error) = self
            .converter
            .convert(frame.as_raw_texture(), &slot.texture)
        {
            if let Some(mutex) = &slot.keyed_mutex {
                unsafe {
                    let _ = mutex.ReleaseSync(0);
                }
            }

            slot.available.store(true, Ordering::Release);

            return Err(CaptureError::Conversion(error.to_string()));
        }

        unsafe {
            frame.device_context().Flush();

            if let Some(mutex) = &slot.keyed_mutex
                && let Err(error) = mutex.ReleaseSync(1)
            {
                slot.available.store(true, Ordering::Release);

                return Err(CaptureError::Conversion(error.to_string()));
            }
        }

        let lease = FrameLease {
            _reference: Arc::new(SlotReference {
                available: slot.available.clone(),
            }),
        };

        Ok(Some(CapturedFrame {
            texture: &slot.texture,
            device: frame.device(),
            device_context: frame.device_context(),
            keyed_mutex: slot.keyed_mutex.as_ref(),
            width: self.output.width,
            height: self.output.height,
            dxgi_format: self.output.format.dxgi_format().0 as u32,
            pixel_format: self.output.format,
            timestamp,
            lease: Some(lease),
            retained: Cell::new(false),
        }))
    }
}

impl OutputSlot {
    fn new(device: &ID3D11Device, output: VideoOutput) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: output.width,
            Height: output.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: output.format.dxgi_format(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: if output.shared {
                (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0)
                    as u32
            } else {
                0
            },
        };

        let mut texture = None;
        unsafe {
            device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(|error| CaptureError::Conversion(error.to_string()))?;
        }

        let texture = texture.ok_or_else(|| {
            CaptureError::Conversion("CreateTexture2D returned no texture".to_owned())
        })?;

        let keyed_mutex = if output.shared {
            Some(
                texture
                    .cast::<IDXGIKeyedMutex>()
                    .map_err(|error| CaptureError::Conversion(error.to_string()))?,
            )
        } else {
            None
        };

        Ok(Self {
            texture,
            keyed_mutex,
            available: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        })
    }
}

struct RateControl {
    interval_nanos: AtomicU64,
    generation: AtomicU64,
    fps_bits: AtomicU64,
}

impl RateControl {
    fn new(output_fps: f64) -> Result<Self> {
        let (fps_bits, interval_nanos) = Self::fps_state(output_fps)?;

        Ok(Self {
            interval_nanos: AtomicU64::new(interval_nanos),
            generation: AtomicU64::new(0),
            fps_bits: AtomicU64::new(fps_bits),
        })
    }

    fn set_fps(&self, output_fps: f64) -> Result<()> {
        let (fps_bits, interval_nanos) = Self::fps_state(output_fps)?;
        self.interval_nanos.store(interval_nanos, Ordering::Relaxed);
        self.fps_bits.store(fps_bits, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Release);

        Ok(())
    }

    fn output_fps(&self) -> f64 {
        f64::from_bits(self.fps_bits.load(Ordering::Relaxed))
    }

    fn snapshot(&self) -> (u64, u64) {
        (
            self.generation.load(Ordering::Acquire),
            self.interval_nanos.load(Ordering::Relaxed),
        )
    }

    fn fps_state(output_fps: f64) -> Result<(u64, u64)> {
        if !output_fps.is_finite() || output_fps <= 0.0 || output_fps > MAX_OUTPUT_FPS {
            return Err(CaptureError::InvalidOutputFps(output_fps));
        }

        let interval_nanos = (1_000_000_000.0 / output_fps).round() as u64;
        Ok((output_fps.to_bits(), interval_nanos.max(1)))
    }
}

#[derive(Default)]
struct FrameLimiter {
    generation: u64,
    next_deadline: Option<Instant>,
}

impl FrameLimiter {
    fn should_emit(&mut self, rate: &RateControl, now: Instant) -> bool {
        let (generation, interval_nanos) = rate.snapshot();
        let interval = Duration::from_nanos(interval_nanos);

        if self.generation != generation {
            self.generation = generation;
            self.next_deadline = None;
        }

        let Some(deadline) = self.next_deadline else {
            self.next_deadline = Some(now + interval);
            return true;
        };

        if now + EARLY_FRAME_TOLERANCE < deadline {
            return false;
        }

        self.next_deadline = if now >= deadline + interval {
            Some(now + interval)
        } else {
            Some(deadline + interval)
        };

        true
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn duration_from_ticks(ticks: i64) -> Duration {
    Duration::from_nanos((ticks.max(0) as u64).saturating_mul(100))
}
