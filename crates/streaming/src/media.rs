//! Conversion between codec frame types and the WebRTC C ABI.

use std::{ffi::c_void, fmt, mem::size_of, ptr, slice, sync::Arc};

use windows::{
    Win32::Graphics::{Direct3D11::ID3D11Texture2D, Dxgi::IDXGIKeyedMutex},
    core::Interface,
};

pub use codec::{AudioFrame, VideoFrame, VideoFramePayload, VideoFrameType};

/// Failure while converting media values to or from their C ABI forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaConversionError {
    /// An audio frame has invalid sample data.
    InvalidAudioFrame,
    /// A video frame has invalid dimensions, planes, strides, or native data.
    InvalidVideoFrame,
}

impl fmt::Display for MediaConversionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidAudioFrame => "invalid audio frame",
            Self::InvalidVideoFrame => "invalid video frame",
        })
    }
}

impl std::error::Error for MediaConversionError {}

/// Owns the C frame wrapper while WebRTC consumes it.
pub(crate) struct RawVideoFrame {
    pub(crate) raw: crate::cxx::IVideoFrame,
    lease: *mut c_void,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
}

/// Converts one codec frame into a borrowed C frame.
pub(crate) fn video_frame_to_raw(
    frame: &VideoFrame,
) -> Result<RawVideoFrame, MediaConversionError> {
    if frame.width == 0 || frame.height == 0 || frame.timestamp_us > i64::MAX as u64 {
        return Err(MediaConversionError::InvalidVideoFrame);
    }

    let mut raw = zeroed_frame();
    raw.width = frame.width;
    raw.height = frame.height;
    raw.timestamp = frame.timestamp_us as i64;
    raw.rtp_timestamp = frame.rtp_timestamp;

    match &frame.payload {
        VideoFramePayload::D3D11Texture {
            texture,
            array_index,
        } => {
            let mut description =
                windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC::default();
            unsafe {
                texture.GetDesc(&mut description);
            }
            let device = unsafe { texture.GetDevice() }
                .map_err(|_| MediaConversionError::InvalidVideoFrame)?;
            let lease = Arc::into_raw(Arc::clone(texture))
                .cast_mut()
                .cast::<c_void>();
            raw.buffer_type = crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNative;
            raw.native_frame = crate::cxx::RTCNativeVideoFrame {
                kind: crate::cxx::RTCNativeFrameKind::RTCNativeFrameKindD3D11Texture,
                device: device.as_raw(),
                object: texture.as_raw(),
                array_index: *array_index,
                format: description.Format.0 as u32,
                width: frame.width,
                height: frame.height,
                timestamp_us: frame.timestamp_us as i64,
                rtp_timestamp: frame.rtp_timestamp,
                texture_lease: crate::cxx::RTCVideoFrameLease {
                    context: lease,
                    retain: Some(retain_texture),
                    release: Some(release_texture),
                },
            };
            Ok(RawVideoFrame {
                raw,
                lease,
                release: Some(release_texture),
            })
        }
        VideoFramePayload::Software { data, strides } => {
            let chroma_height = frame.height.div_ceil(2) as usize;
            let offsets = [
                0usize,
                (strides[0] as usize)
                    .checked_mul(frame.height as usize)
                    .ok_or(MediaConversionError::InvalidVideoFrame)?,
                0,
            ];
            let offset_v = offsets[1]
                .checked_add(
                    (strides[1] as usize)
                        .checked_mul(chroma_height)
                        .ok_or(MediaConversionError::InvalidVideoFrame)?,
                )
                .ok_or(MediaConversionError::InvalidVideoFrame)?;
            let required = offset_v
                .checked_add(
                    (strides[2] as usize)
                        .checked_mul(chroma_height)
                        .ok_or(MediaConversionError::InvalidVideoFrame)?,
                )
                .ok_or(MediaConversionError::InvalidVideoFrame)?;
            let chroma_width = frame.width.div_ceil(2);
            if data.len() < required
                || strides[0] < frame.width
                || strides[1] < chroma_width
                || strides[2] < chroma_width
            {
                return Err(MediaConversionError::InvalidVideoFrame);
            }

            raw.buffer_type = crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420;
            raw.plane_count = 3;
            raw.planes[0] = data.as_ptr();
            raw.planes[1] = unsafe { data.as_ptr().add(offsets[1]) };
            raw.planes[2] = unsafe { data.as_ptr().add(offset_v) };
            raw.strides[0] = strides[0];
            raw.strides[1] = strides[1];
            raw.strides[2] = strides[2];
            Ok(RawVideoFrame {
                raw,
                lease: ptr::null_mut(),
                release: None,
            })
        }
    }
}

/// Converts one borrowed C frame into an owned codec frame.
pub(crate) fn video_frame_from_raw(
    raw: &crate::cxx::IVideoFrame,
    ty: VideoFrameType,
) -> Result<VideoFrame, MediaConversionError> {
    if raw.width == 0 || raw.height == 0 || raw.timestamp < 0 {
        return Err(MediaConversionError::InvalidVideoFrame);
    }

    let payload = match raw.buffer_type {
        crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeNative => {
            let native = &raw.native_frame;
            if native.kind != crate::cxx::RTCNativeFrameKind::RTCNativeFrameKindD3D11Texture
                || native.device.is_null()
                || native.object.is_null()
                || native.width != raw.width
                || native.height != raw.height
                || native.texture_lease.context.is_null()
                || native.texture_lease.retain.is_none()
                || native.texture_lease.release.is_none()
            {
                return Err(MediaConversionError::InvalidVideoFrame);
            }

            unsafe {
                native.texture_lease.retain.unwrap()(native.texture_lease.context);
            }
            let texture =
                unsafe { Arc::from_raw(native.texture_lease.context.cast::<ID3D11Texture2D>()) };
            if texture.as_raw() != native.object {
                drop(texture);
                return Err(MediaConversionError::InvalidVideoFrame);
            }

            VideoFramePayload::D3D11Texture {
                texture,
                array_index: native.array_index,
            }
        }
        crate::cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420 => {
            let (data, strides) = pack_i420(raw)?;
            VideoFramePayload::Software {
                data: Arc::from(data.into_boxed_slice()),
                strides,
            }
        }
    };

    Ok(VideoFrame {
        ty,
        width: raw.width,
        height: raw.height,
        timestamp_us: raw.timestamp as u64,
        rtp_timestamp: raw.rtp_timestamp,
        payload,
    })
}

fn pack_i420(raw: &crate::cxx::IVideoFrame) -> Result<(Vec<u8>, [u32; 3]), MediaConversionError> {
    if raw.plane_count < 3 {
        return Err(MediaConversionError::InvalidVideoFrame);
    }

    let width = raw.width as usize;
    let height = raw.height as usize;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let strides = [
        raw.strides[0] as usize,
        raw.strides[1] as usize,
        raw.strides[2] as usize,
    ];
    let minimum_strides = [width, chroma_width, chroma_width];
    let rows = [height, chroma_height, chroma_height];
    for index in 0..3 {
        if raw.planes[index].is_null() || strides[index] < minimum_strides[index] {
            return Err(MediaConversionError::InvalidVideoFrame);
        }
    }

    let mut offsets = [0usize; 3];
    let mut total = 0usize;
    for index in 0..3 {
        offsets[index] = total;
        total = strides[index]
            .checked_mul(rows[index])
            .and_then(|size| total.checked_add(size))
            .ok_or(MediaConversionError::InvalidVideoFrame)?;
    }

    let mut data = vec![0u8; total];
    for index in 0..3 {
        unsafe {
            ptr::copy_nonoverlapping(
                raw.planes[index],
                data.as_mut_ptr().add(offsets[index]),
                strides[index] * rows[index],
            );
        }
    }

    Ok((data, [raw.strides[0], raw.strides[1], raw.strides[2]]))
}

impl Drop for RawVideoFrame {
    fn drop(&mut self) {
        if !self.lease.is_null()
            && let Some(release) = self.release
        {
            unsafe {
                release(self.lease);
            }
        }
    }
}

unsafe extern "C" fn retain_texture(context: *mut c_void) {
    if !context.is_null() {
        unsafe {
            Arc::increment_strong_count(context.cast::<ID3D11Texture2D>());
        }
    }
}

unsafe extern "C" fn release_texture(context: *mut c_void) {
    if !context.is_null() {
        unsafe {
            let texture = context.cast::<ID3D11Texture2D>();
            Arc::increment_strong_count(texture);
            let texture_ref = Arc::from_raw(texture);
            let last_external = Arc::strong_count(&texture_ref) <= 3;
            drop(texture_ref);

            if last_external {
                return_texture_to_writer(&*texture);
            }

            Arc::decrement_strong_count(texture);
        }
    }
}

unsafe fn return_texture_to_writer(texture: &ID3D11Texture2D) {
    let Ok(mutex) = texture.cast::<IDXGIKeyedMutex>() else {
        return;
    };
    unsafe {
        if mutex.AcquireSync(1, 0).is_ok() {
            let _ = mutex.ReleaseSync(0);
            tracing::debug!("returned unused shared texture to capture");
        }
    }
}

fn zeroed_frame() -> crate::cxx::IVideoFrame {
    unsafe { std::mem::zeroed() }
}

impl TryFrom<&crate::cxx::IAudioFrame> for AudioFrame {
    type Error = MediaConversionError;

    fn try_from(raw: &crate::cxx::IAudioFrame) -> Result<Self, Self::Error> {
        if raw.size > 0 && raw.data.is_null() || !raw.size.is_multiple_of(size_of::<i16>()) {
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
                unsafe { slice::from_raw_parts(raw.data, raw.size / size_of::<i16>()) }.to_vec()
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

pub(crate) trait MediaFrame: Send + Sync + 'static {
    type Raw;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self>
    where
        Self: Sized;

    unsafe fn free(raw: *mut Self::Raw);
}

impl MediaFrame for VideoFrame {
    type Raw = crate::cxx::IVideoFrame;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self> {
        video_frame_from_raw(raw, VideoFrameType::Delta).ok()
    }

    unsafe fn free(raw: *mut Self::Raw) {
        unsafe {
            crate::cxx::rtc_free_video_frame(raw);
        }
    }
}

impl MediaFrame for AudioFrame {
    type Raw = crate::cxx::IAudioFrame;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self> {
        AudioFrame::try_from(raw).ok()
    }

    unsafe fn free(raw: *mut Self::Raw) {
        unsafe {
            crate::cxx::rtc_free_audio_frame(raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use codec::{VideoFrame, VideoFramePayload, VideoFrameType};

    use super::{video_frame_from_raw, video_frame_to_raw};

    #[test]
    fn i420_frame_round_trips_through_the_c_abi() {
        let data = Arc::from([1_u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let frame = VideoFrame::i420(VideoFrameType::Delta, data, [4, 2, 2], 2, 2, 10, 20);
        let raw = video_frame_to_raw(&frame).expect("frame should convert");
        let decoded =
            video_frame_from_raw(&raw.raw, VideoFrameType::Key).expect("frame should decode");

        assert_eq!(decoded.ty, VideoFrameType::Key);
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.timestamp_us, 10);
        assert_eq!(decoded.rtp_timestamp, 20);
        let VideoFramePayload::Software { data, strides } = decoded.payload else {
            panic!("expected software payload");
        };
        assert_eq!(strides, [4, 2, 2]);
        assert_eq!(data.as_ref(), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }
}
