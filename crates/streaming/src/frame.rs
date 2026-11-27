//! Audio and video frame types shared with WebRTC.

use std::{ffi::c_void, fmt, ptr};

use crate::media::MediaConversionError;

/// One PCM frame of signed 16-bit samples, interleaved by channel.
#[derive(Clone, Debug)]
pub struct AudioFrame {
    /// Number of samples in each channel.
    pub frames: usize,
    /// Number of interleaved channels.
    pub channels: usize,
    /// Sample rate in hertz.
    pub sample_rate: i32,
    /// Capture time in milliseconds.
    pub timestamp_ms: i64,
    /// Interleaved samples.
    pub samples: Vec<i16>,
}

impl TryFrom<&crate::cxx::IAudioFrame> for AudioFrame {
    type Error = MediaConversionError;

    fn try_from(raw: &crate::cxx::IAudioFrame) -> Result<Self, Self::Error> {
        if raw.size > 0 && raw.data.is_null() {
            return Err(MediaConversionError::InvalidAudioFrame);
        }

        if !raw.size.is_multiple_of(size_of::<i16>()) {
            return Err(MediaConversionError::InvalidAudioFrame);
        }

        Ok(Self {
            frames: raw.frames,
            channels: raw.channels,
            sample_rate: raw.sample_rate,
            timestamp_ms: raw.timestamp,
            samples: if raw.size == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(raw.data, raw.size / size_of::<i16>()) }
                    .to_vec()
            },
        })
    }
}

impl From<&AudioFrame> for crate::cxx::IAudioFrame {
    fn from(frame: &AudioFrame) -> Self {
        Self {
            size: frame.samples.len() * size_of::<i16>(),
            frames: frame.frames,
            channels: frame.channels,
            sample_rate: frame.sample_rate,
            timestamp: frame.timestamp_ms,
            data: frame.samples.as_ptr(),
        }
    }
}

/// Pixel/storage type of a video frame buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoFrameBufferType {
    /// An external hardware or texture-backed buffer.
    Native,
    /// 8-bit planar 4:2:0.
    #[default]
    I420,
    /// 8-bit planar 4:2:0 with alpha.
    I420A,
    /// 8-bit planar 4:2:2.
    I422,
    /// 8-bit planar 4:4:4.
    I444,
    /// 10-bit planar 4:2:0 stored in 16-bit samples.
    I010,
    /// 10-bit planar 4:2:2 stored in 16-bit samples.
    I210,
    /// 10-bit planar 4:4:4 stored in 16-bit samples.
    I410,
    /// 8-bit semi-planar NV12.
    NV12,
}

#[derive(Clone, Copy)]
struct FrameLayout {
    plane_count: usize,
    minimum_widths: [usize; 4],
    rows: [usize; 4],
    bytes_per_sample: usize,
}

impl VideoFrameBufferType {
    fn layout(self, width: u32, height: u32) -> Option<FrameLayout> {
        let width = width as usize;
        let height = height as usize;
        let half_width = width.div_ceil(2);
        let half_height = height.div_ceil(2);
        let (plane_count, minimum_widths, rows, bytes_per_sample) = match self {
            Self::Native => return None,
            Self::I420 => (
                3,
                [width, half_width, half_width, 0],
                [height, half_height, half_height, 0],
                1,
            ),
            Self::I420A => (
                4,
                [width, half_width, half_width, width],
                [height, half_height, half_height, height],
                1,
            ),
            Self::I422 => (
                3,
                [width, half_width, half_width, 0],
                [height, height, height, 0],
                1,
            ),
            Self::I444 => (3, [width, width, width, 0], [height, height, height, 0], 1),
            Self::I010 => (
                3,
                [width, half_width, half_width, 0],
                [height, half_height, half_height, 0],
                2,
            ),
            Self::I210 => (
                3,
                [width, half_width, half_width, 0],
                [height, height, height, 0],
                2,
            ),
            Self::I410 => (3, [width, width, width, 0], [height, height, height, 0], 2),
            Self::NV12 => (2, [width, width, 0, 0], [height, half_height, 0, 0], 1),
        };

        Some(FrameLayout {
            plane_count,
            minimum_widths,
            rows,
            bytes_per_sample,
        })
    }
}

impl From<VideoFrameBufferType> for crate::cxx::RTCVideoFrameBufferType {
    fn from(value: VideoFrameBufferType) -> Self {
        match value {
            VideoFrameBufferType::Native => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNative
            }
            VideoFrameBufferType::I420 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420
            }
            VideoFrameBufferType::I420A => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420A
            }
            VideoFrameBufferType::I422 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI422
            }
            VideoFrameBufferType::I444 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI444
            }
            VideoFrameBufferType::I010 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI010
            }
            VideoFrameBufferType::I210 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI210
            }
            VideoFrameBufferType::I410 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI410
            }
            VideoFrameBufferType::NV12 => {
                crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNV12
            }
        }
    }
}

impl From<crate::cxx::RTCVideoFrameBufferType> for VideoFrameBufferType {
    fn from(value: crate::cxx::RTCVideoFrameBufferType) -> Self {
        match value {
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNative => {
                VideoFrameBufferType::Native
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420 => {
                VideoFrameBufferType::I420
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420A => {
                VideoFrameBufferType::I420A
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI422 => {
                VideoFrameBufferType::I422
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI444 => {
                VideoFrameBufferType::I444
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI010 => {
                VideoFrameBufferType::I010
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI210 => {
                VideoFrameBufferType::I210
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI410 => {
                VideoFrameBufferType::I410
            }
            crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNV12 => {
                VideoFrameBufferType::NV12
            }
        }
    }
}

/// Native storage kind of a captured or decoded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeFrameKind {
    /// A Direct3D 11 texture, as produced by desktop capture.
    D3D11Texture,
    /// A CUDA device pointer, as produced by NVDEC.
    CudaBuffer,
}

impl NativeFrameKind {
    pub(crate) fn into_raw(self) -> crate::cxx::RTCNativeFrameKind {
        match self {
            Self::D3D11Texture => crate::cxx::RTCNativeFrameKind::RTCNativeFrameKindD3D11Texture,
            Self::CudaBuffer => crate::cxx::RTCNativeFrameKind::RTCNativeFrameKindCudaBuffer,
        }
    }
}

/// A captured native frame pushed into a video track without a CPU copy.
///
/// The caller keeps ownership of the texture. `librtc` takes its own reference
/// before `add_native_frame` returns, so the texture can be released straight
/// away.
#[derive(Clone, Copy, Debug)]
pub struct NativeVideoFrame {
    /// Native storage kind.
    pub kind: NativeFrameKind,
    /// The `ID3D11Device` that owns `object`. Required for D3D11 textures.
    pub device: *mut c_void,
    /// The `ID3D11Texture2D`, or a `CUdeviceptr`.
    pub object: *mut c_void,
    /// Texture array slice holding the frame.
    pub array_index: u32,
    /// DXGI format, or zero to derive it from the capture format.
    pub format: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Capture time in microseconds.
    pub timestamp_us: i64,
    /// RTP clock timestamp. Video uses a 90 kHz clock.
    pub rtp_timestamp: u32,
    /// Called after WebRTC and the encoder release this native frame.
    pub release: Option<unsafe extern "C" fn(*mut c_void)>,
    /// Context passed to [`NativeVideoFrame::release`].
    pub release_context: *mut c_void,
}

unsafe impl Send for NativeVideoFrame {}
unsafe impl Sync for NativeVideoFrame {}

impl NativeVideoFrame {
    pub(crate) fn to_sys(self) -> crate::cxx::RTCNativeVideoFrame {
        crate::cxx::RTCNativeVideoFrame {
            kind: self.kind.into_raw(),
            device: self.device,
            object: self.object,
            array_index: self.array_index,
            format: self.format,
            width: self.width,
            height: self.height,
            timestamp_us: self.timestamp_us,
            rtp_timestamp: self.rtp_timestamp,
            release: self.release,
            release_ctx: self.release_context,
        }
    }
}

/// An opaque decoded native frame owned by `librtc`.
///
/// Rust never interprets the pixels. Passing the handle to a renderer only
/// forwards the pointer. Dropping this releases one reference.
#[derive(Debug)]
pub struct NativeVideoHandle {
    raw: *mut crate::cxx::RTCNativeVideoHandle,
}

unsafe impl Send for NativeVideoHandle {}
unsafe impl Sync for NativeVideoHandle {}

impl NativeVideoHandle {
    /// Wraps a handle received from `librtc`, taking ownership of one
    /// reference.
    pub(crate) fn from_raw(raw: *mut crate::cxx::RTCNativeVideoHandle) -> Option<Self> {
        if raw.is_null() {
            return None;
        }

        Some(Self { raw })
    }

    /// Returns the raw handle for passing to a native renderer.
    pub fn as_ptr(&self) -> *mut crate::cxx::RTCNativeVideoHandle {
        self.raw
    }

    /// Takes another reference that stays valid independently of this value.
    pub fn retain(&self) -> Self {
        unsafe { crate::cxx::rtc_retain_native_video_frame(self.raw) };
        Self { raw: self.raw }
    }
}

impl Clone for NativeVideoHandle {
    fn clone(&self) -> Self {
        self.retain()
    }
}

impl Drop for NativeVideoHandle {
    fn drop(&mut self) {
        unsafe { crate::cxx::rtc_free_native_video_frame(self.raw) };
    }
}

/// One video frame.
///
/// YUV frames own their planes. Native frames carry a handle owned by `librtc`
/// until dropped.
#[derive(Clone)]
pub struct VideoFrame {
    /// Storage and pixel format.
    pub buffer_type: VideoFrameBufferType,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Capture time in microseconds.
    pub timestamp_us: i64,
    /// RTP clock timestamp. Video uses a 90 kHz clock.
    pub rtp_timestamp: u32,
    /// Plane bytes. Unused planes are empty.
    pub planes: [Vec<u8>; 4],
    /// Bytes from one row to the next in each plane.
    pub strides: [u32; 4],
    /// Decoded GPU frame for [`VideoFrameBufferType::Native`].
    pub native: Option<NativeVideoHandle>,
}

impl fmt::Debug for VideoFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VideoFrame")
            .field("buffer_type", &self.buffer_type)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("timestamp_us", &self.timestamp_us)
            .field("rtp_timestamp", &self.rtp_timestamp)
            .field("planes", &self.planes)
            .field("strides", &self.strides)
            .field("native", &self.native.is_some())
            .finish()
    }
}

impl VideoFrame {
    fn empty(buffer_type: VideoFrameBufferType, raw: &crate::cxx::IVideoFrame) -> Self {
        Self {
            buffer_type,
            width: raw.width,
            height: raw.height,
            timestamp_us: raw.timestamp,
            rtp_timestamp: raw.rtp_timestamp,
            planes: Default::default(),
            strides: [0; 4],
            native: None,
        }
    }

    fn layout(&self) -> Option<FrameLayout> {
        self.buffer_type.layout(self.width, self.height)
    }

    fn fill_planar(&self, out: &mut crate::cxx::IVideoFrame) -> bool {
        let Some(layout) = self.layout() else {
            return false;
        };

        for index in 0..layout.plane_count {
            let stride = self.strides[index] as usize;
            let minimum_stride = layout.minimum_widths[index] * layout.bytes_per_sample;
            let Some(required) = stride.checked_mul(layout.rows[index]) else {
                return false;
            };

            if stride < minimum_stride || required == 0 || self.planes[index].len() < required {
                return false;
            }

            out.planes[index] = self.planes[index].as_ptr();
            out.strides[index] = self.strides[index];
        }

        out.buffer_type = self.buffer_type.into();
        out.plane_count = layout.plane_count as u32;
        true
    }
}

impl TryFrom<&crate::cxx::IVideoFrame> for VideoFrame {
    type Error = MediaConversionError;

    fn try_from(raw: &crate::cxx::IVideoFrame) -> Result<Self, Self::Error> {
        if raw.width == 0 || raw.height == 0 {
            return Err(MediaConversionError::InvalidVideoFrame);
        }

        let buffer_type = raw.buffer_type.into();
        if buffer_type == VideoFrameBufferType::Native {
            // Take our own reference: the C frame handle is only valid for the
            // duration of the callback that delivered it.
            let native = {
                let handle = raw.native_handle;
                if handle.is_null() {
                    None
                } else {
                    unsafe { crate::cxx::rtc_retain_native_video_frame(handle) };
                    NativeVideoHandle::from_raw(handle)
                }
            };

            return Ok(Self {
                native,
                ..Self::empty(buffer_type, raw)
            });
        }

        let layout = buffer_type
            .layout(raw.width, raw.height)
            .ok_or(MediaConversionError::InvalidVideoFrame)?;
        if raw.plane_count != layout.plane_count as u32 {
            return Err(MediaConversionError::InvalidVideoFrame);
        }

        let mut frame = Self::empty(buffer_type, raw);
        for index in 0..layout.plane_count {
            let plane = raw.planes[index];
            let stride = raw.strides[index];
            let minimum_stride = layout.minimum_widths[index] * layout.bytes_per_sample;
            if plane.is_null() || (stride as usize) < minimum_stride {
                return Err(MediaConversionError::InvalidVideoFrame);
            }

            let length = (stride as usize)
                .checked_mul(layout.rows[index])
                .ok_or(MediaConversionError::InvalidVideoFrame)?;

            frame.planes[index] = unsafe { std::slice::from_raw_parts(plane, length) }.to_vec();
            frame.strides[index] = stride;
        }

        Ok(frame)
    }
}

/// Owns the C frame wrapper while `librtc` uses it.
pub(crate) struct RawEncodedVideoFrame {
    pub(crate) raw: crate::cxx::IVideoFrame,
}

impl TryFrom<&VideoFrame> for RawEncodedVideoFrame {
    type Error = MediaConversionError;

    fn try_from(frame: &VideoFrame) -> Result<Self, Self::Error> {
        if frame.width == 0 || frame.height == 0 {
            return Err(MediaConversionError::InvalidVideoFrame);
        }

        let mut raw = crate::cxx::IVideoFrame {
            buffer_type: frame.buffer_type.into(),
            width: frame.width,
            height: frame.height,
            timestamp: frame.timestamp_us,
            rtp_timestamp: frame.rtp_timestamp,
            plane_count: 0,
            planes: [ptr::null(); 4],
            strides: [0; 4],
            native_handle: ptr::null_mut(),
        };

        // Native frame handles cannot be re-sent through this path: they are
        // produced by the decoder, not owned by Rust. Sending one back would
        // need a round trip librtc does not support.
        if frame.buffer_type == VideoFrameBufferType::Native {
            return Err(MediaConversionError::InvalidVideoFrame);
        }

        frame
            .fill_planar(&mut raw)
            .then_some(Self { raw })
            .ok_or(MediaConversionError::InvalidVideoFrame)
    }
}
