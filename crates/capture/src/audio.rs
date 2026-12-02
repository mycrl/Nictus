//! Low-latency Windows output-loopback capture.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use convert::{AudioConverter, ProcessResult};
use cpal::{
    Data, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const DEFAULT_CHANNELS: u16 = 2;
const DEFAULT_FRAME_DURATION_MS: u32 = 10;

/// Errors returned by system-audio capture.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AudioCaptureError {
    /// No Windows audio output device is available.
    #[error("no audio output device is available")]
    NoOutputDevice,

    /// The configured output device was not found.
    #[error("audio output device not found: {0}")]
    DeviceNotFound(String),

    /// CPAL failed to query or configure the output device.
    #[error("audio device operation failed: {0}")]
    Device(String),

    /// The requested output format is invalid.
    #[error("invalid audio capture options: {0}")]
    InvalidOptions(&'static str),

    /// The output device reported a sample format that cannot be converted.
    #[error("unsupported audio sample format: {0}")]
    UnsupportedSampleFormat(String),

    /// FFmpeg could not create or run the audio converter.
    #[error("audio conversion failed: {0}")]
    ConversionFailed(#[from] convert::AudioError),
}

/// Format and chunking settings for loopback capture.
///
/// Audio is converted with FFmpeg's `libswresample` to interleaved signed
/// 16-bit PCM. Every [`AudioSink`] callback receives exactly one chunk of
/// `sample_rate * frame_duration_ms / 1000` frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioCaptureOptions {
    /// Output endpoint name, or `None` for the default endpoint.
    pub device: Option<String>,
    /// Output sample rate in hertz.
    pub sample_rate: u32,
    /// Output channels. WebRTC normally uses mono or stereo.
    pub channels: u16,
    /// Duration of each emitted chunk in milliseconds.
    pub frame_duration_ms: u32,
}

impl Default for AudioCaptureOptions {
    fn default() -> Self {
        Self {
            device: None,
            sample_rate: DEFAULT_SAMPLE_RATE,
            channels: DEFAULT_CHANNELS,
            frame_duration_ms: DEFAULT_FRAME_DURATION_MS,
        }
    }
}

impl AudioCaptureOptions {
    /// Validates the output sample rate, channel count, and chunk duration.
    pub fn validate(&self) -> Result<(), AudioCaptureError> {
        if self.sample_rate == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "sample_rate must be positive",
            ));
        }

        if self.channels == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "channels must be positive",
            ));
        }

        if self.frame_duration_ms == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "frame_duration_ms must be positive",
            ));
        }

        Ok(())
    }

    /// Returns the number of PCM frames in one output chunk.
    pub fn chunk_frames(&self) -> Result<u32, AudioCaptureError> {
        self.validate()?;

        let frames = u64::from(self.sample_rate)
            .checked_mul(u64::from(self.frame_duration_ms))
            .ok_or(AudioCaptureError::InvalidOptions("chunk is too large"))?
            / 1000;

        if frames == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "frame duration contains no PCM frames",
            ));
        }

        u32::try_from(frames).map_err(|_| AudioCaptureError::InvalidOptions("chunk is too large"))
    }
}

/// Metadata for one output endpoint that can be captured as loopback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    /// Device name used by [`AudioCapture::new`].
    pub name: String,
    /// Whether this is the default output device.
    pub default: bool,
}

/// One borrowed block of interleaved signed 16-bit PCM.
pub struct AudioFrame<'a> {
    sample_rate: u32,
    channels: u16,
    frames: u32,
    timestamp: Duration,
    samples: &'a [i16],
}

impl AudioFrame<'_> {
    /// Sample rate in hertz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of interleaved channels.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Number of PCM frames in each channel.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Time since the loopback stream started.
    pub fn timestamp(&self) -> Duration {
        self.timestamp
    }

    /// Interleaved PCM samples. The length is `frames * channels`.
    pub fn samples(&self) -> &[i16] {
        self.samples
    }
}

/// Receives fixed-size output chunks on the CPAL audio thread.
pub trait AudioSink: Send + Sync + 'static {
    /// Handles one chunk synchronously. This callback must not block.
    fn on_audio(&self, frame: &AudioFrame<'_>);
}

impl<T> AudioSink for Arc<T>
where
    T: AudioSink + ?Sized,
{
    fn on_audio(&self, frame: &AudioFrame<'_>) {
        (**self).on_audio(frame);
    }
}

/// Captures the Windows output mix through WASAPI loopback.
pub struct AudioCapture {
    stream: Stream,
    sink: Arc<dyn AudioSink>,
    running: bool,
}

impl AudioCapture {
    /// Opens the selected output endpoint using stereo 48 kHz, 10 ms chunks.
    ///
    /// `device_name` is matched against the names returned by
    /// [`list_audio_devices`]. `None` uses the default output endpoint.
    pub fn new<S>(device_name: Option<&str>, sink: S) -> Result<Self, AudioCaptureError>
    where
        S: AudioSink,
    {
        Self::new_with_options(
            AudioCaptureOptions {
                device: device_name.map(ToOwned::to_owned),
                ..AudioCaptureOptions::default()
            },
            sink,
        )
    }

    /// Opens the selected output endpoint with explicit output settings.
    pub fn new_with_options<S>(
        options: AudioCaptureOptions,
        sink: S,
    ) -> Result<Self, AudioCaptureError>
    where
        S: AudioSink,
    {
        let host = cpal::default_host();
        let device = match options.device.as_deref() {
            Some(name) => host
                .output_devices()
                .map_err(|error| AudioCaptureError::Device(error.to_string()))?
                .find(|device| device.to_string() == name)
                .ok_or_else(|| AudioCaptureError::DeviceNotFound(name.to_owned()))?,
            None => host
                .default_output_device()
                .ok_or(AudioCaptureError::NoOutputDevice)?,
        };

        let supported = device
            .default_output_config()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        let sample_format = supported.sample_format();
        if !supports_sample_format(sample_format) {
            return Err(AudioCaptureError::UnsupportedSampleFormat(format!(
                "{sample_format:?}"
            )));
        }

        let config: StreamConfig = supported.into();
        let input_rate = config.sample_rate;
        let input_channels = config.channels;
        let frame_frames = options.chunk_frames()?;

        let mut converter = AudioConverter::new(
            input_rate,
            input_channels,
            options.sample_rate,
            options.channels,
            frame_frames,
        )?;

        let sink: Arc<dyn AudioSink> = Arc::new(sink);
        let callback_sink = sink.clone();
        let started = Instant::now();
        let mut scratch = Vec::<f32>::new();
        let mut active = true;

        let stream = device
            .build_input_stream_raw(
                config,
                sample_format,
                move |data, _| {
                    if !active {
                        return;
                    }

                    let timestamp_us =
                        i64::try_from(started.elapsed().as_micros()).unwrap_or(i64::MAX);

                    let samples = match sample_format {
                        SampleFormat::F32 => data.as_slice::<f32>().unwrap_or_default(),
                        format => {
                            if !write_f32_samples(data, format, &mut scratch) {
                                active = false;
                                return;
                            }
                            scratch.as_slice()
                        }
                    };

                    let input_frames = samples.len() / usize::from(input_channels);
                    if input_frames == 0 {
                        return;
                    }

                    let context = FrameContext {
                        sink: callback_sink.as_ref(),
                        sample_rate: options.sample_rate,
                        channels: options.channels,
                    };

                    let result = converter.process(samples, timestamp_us, |frame| {
                        context.sink.on_audio(&AudioFrame {
                            sample_rate: context.sample_rate,
                            channels: context.channels,
                            frames: frame.frames(),
                            timestamp: Duration::from_micros(frame.timestamp_us().max(0) as u64),
                            samples: frame.samples(),
                        });

                        true
                    });

                    match result {
                        Ok(ProcessResult::Continue) => {}
                        Ok(ProcessResult::Stopped) => active = false,
                        Err(error) => {
                            tracing::error!(%error, "FFmpeg audio conversion failed");

                            active = false;
                        }
                    }
                },
                |error| {
                    tracing::error!(%error, "WASAPI loopback stream failed");

                    // The stream owns its recovery; the session error path
                    // receives failures raised while opening or starting it.
                },
                None,
            )
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        tracing::info!(
            target: "capture",
            options = ?options,
            input_rate,
            input_channels,
            chunk_frames = frame_frames,
            "system audio capture configured"
        );

        Ok(Self {
            stream,
            sink,
            running: false,
        })
    }

    /// Starts loopback capture.
    pub fn start(&mut self) -> Result<(), AudioCaptureError> {
        if self.running {
            return Ok(());
        }

        self.stream
            .play()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        self.running = true;

        tracing::info!(target: "capture", "system audio capture started");

        Ok(())
    }

    /// Pauses loopback capture.
    pub fn stop(&mut self) -> Result<(), AudioCaptureError> {
        if !self.running {
            return Ok(());
        }

        self.stream
            .pause()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        self.running = false;

        tracing::info!(target: "capture", "system audio capture stopped");

        Ok(())
    }

    /// Returns the currently installed sink.
    pub fn sink(&self) -> &Arc<dyn AudioSink> {
        &self.sink
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Lists output endpoints that can be captured as loopback.
pub fn list_audio_devices() -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
    let host = cpal::default_host();
    let default = host
        .default_output_device()
        .map(|device| device.to_string());

    let devices = host
        .output_devices()
        .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

    devices
        .map(|device| {
            let name = device.to_string();
            Ok(AudioDeviceInfo {
                default: default.as_deref() == Some(name.as_str()),
                name,
            })
        })
        .collect()
}

fn supports_sample_format(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U24
            | SampleFormat::U32
            | SampleFormat::U64
            | SampleFormat::F32
            | SampleFormat::F64
    )
}

fn write_f32_samples(data: &Data, format: SampleFormat, output: &mut Vec<f32>) -> bool {
    output.clear();

    let converted = match format {
        SampleFormat::I8 => extend_samples(data, output, |value: i8| {
            f32::from(value) / f32::from(i8::MAX)
        }),
        SampleFormat::U8 => {
            extend_samples(data, output, |value: u8| (f32::from(value) - 128.0) / 128.0)
        }
        SampleFormat::I16 => extend_samples(data, output, |value: i16| {
            f32::from(value) / f32::from(i16::MAX)
        }),
        SampleFormat::U16 => extend_samples(data, output, |value: u16| {
            (f32::from(value) - 32768.0) / 32768.0
        }),
        SampleFormat::I24 => extend_samples(data, output, |value: i32| value as f32 / 8_388_608.0),
        SampleFormat::U24 => extend_samples(data, output, |value: i32| {
            (value as f32 - 8_388_608.0) / 8_388_608.0
        }),
        SampleFormat::I32 => {
            extend_samples(data, output, |value: i32| value as f32 / i32::MAX as f32)
        }
        SampleFormat::U32 => extend_samples(data, output, |value: u32| {
            (value as f32 - 2_147_483_648.0) / 2_147_483_648.0
        }),
        SampleFormat::I64 => extend_samples(data, output, |value: i64| {
            (value as f64 / i64::MAX as f64) as f32
        }),
        SampleFormat::U64 => extend_samples(data, output, |value: u64| {
            ((value as f64 - 9_223_372_036_854_775_808.0) / 9_223_372_036_854_775_808.0) as f32
        }),
        SampleFormat::F32 => {
            let Some(samples) = data.as_slice::<f32>() else {
                return false;
            };

            output.extend_from_slice(samples);

            true
        }
        SampleFormat::F64 => extend_samples(data, output, |value: f64| value as f32),
        SampleFormat::DsdU8 | SampleFormat::DsdU16 | SampleFormat::DsdU32 | _ => false,
    };

    if !converted {
        output.clear();
    }

    converted
}

fn extend_samples<T>(data: &Data, output: &mut Vec<f32>, convert: impl Fn(T) -> f32) -> bool
where
    T: Copy + cpal::SizedSample,
{
    let Some(samples) = data.as_slice::<T>() else {
        return false;
    };

    output.extend(samples.iter().copied().map(convert));

    true
}

struct FrameContext<'a> {
    sink: &'a dyn AudioSink,
    sample_rate: u32,
    channels: u16,
}
