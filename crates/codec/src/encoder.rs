//! Backend-agnostic FFmpeg video encoder facade and shared ownership types.

#[allow(non_snake_case)]
mod Fallback;

#[allow(non_snake_case)]
mod NVIDIAEncoder;

#[allow(non_snake_case)]
mod QuickSyncVideo;

use std::{
    ffi::{CString, c_void},
    sync::Arc,
    task::Poll,
};

use ffmpeg_sys_next::avcodec_find_encoder_by_name;
use hal::{Graphics, Texture};
use thiserror::Error;

use crate::{PacketRef, VideoCodec, VideoCodecId, VideoCodecType, VideoFrame};

use self::{
    Fallback::Encoder as FallbackEncoder, NVIDIAEncoder::Encoder as NvidiaEncoder,
    QuickSyncVideo::Encoder as QsvEncoder,
};

/// Failure while configuring or using a [`VideoEncoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum VideoEncoderError {
    /// The encoder hardware device could not be created.
    #[error("failed to create the encoder hardware device")]
    CreateHardwareDevice,
    /// FFmpeg could not initialize the D3D11 device context.
    #[error("failed to initialize the D3D11 device context")]
    InitHardwareDevice,
    /// FFmpeg could not allocate the D3D11 hardware-frame context.
    #[error("failed to allocate the D3D11 hardware-frame context")]
    CreateHardwareFrames,
    /// FFmpeg could not initialize the D3D11 hardware-frame context.
    #[error("failed to initialize the D3D11 hardware-frame context")]
    InitHardwareFrames,
    /// FFmpeg could not derive a QSV device from the D3D11 device.
    #[error("failed to derive the QSV device from D3D11")]
    CreateQsvDevice,
    /// FFmpeg could not derive QSV hardware frames from D3D11 frames.
    #[error("failed to derive QSV hardware frames from D3D11")]
    CreateQsvFrames,
    /// FFmpeg does not provide the requested encoder.
    #[error("requested encoder is unavailable")]
    CodecNotFound,
    /// FFmpeg could not allocate an encoder context.
    #[error("failed to allocate the encoder context")]
    CreateContext,
    /// FFmpeg rejected the encoder configuration.
    #[error("failed to open the encoder")]
    OpenCodec,
    /// FFmpeg could not allocate the packet that receives encoded output.
    #[error("failed to allocate the encoder packet")]
    CreatePacket,
    /// The configured codec is a decoder instead of an encoder.
    #[error("codec is not an encoder")]
    InvalidCodec,
    /// The requested geometry is invalid for 4:2:0 video.
    #[error("width and height must be non-zero even values representable as i32")]
    InvalidDimensions,
    /// The encoder requires a non-zero frame rate.
    #[error("frame rate must be greater than zero")]
    InvalidFrameRate,
    /// The bitrate range is empty or inconsistent.
    #[error(
        "bitrates must be non-zero, max_bitrate must be at least min_bitrate, and bitrate must not exceed max_bitrate"
    )]
    InvalidBitrate,
    /// The frame has no usable payload.
    #[error("video frame has no usable payload")]
    UnsupportedFrame,
    /// A hardware encoder received a software frame.
    #[error("encoder implementation does not accept this frame storage kind")]
    FrameKindMismatch,
    /// A software frame cannot be produced or has invalid layout.
    #[error("software frame data does not match its dimensions and strides")]
    InvalidSoftwareFrame,
    /// FFmpeg could not create the software pixel converter.
    #[error("failed to create the software pixel converter")]
    CreateSoftwareConverter,
    /// FFmpeg could not convert aligned NV12 to I420.
    #[error("failed to convert software NV12 to I420")]
    ConvertSoftwareFrame,
    /// The texture format cannot be encoded directly or converted.
    #[error("video frame texture format is not supported")]
    UnsupportedTextureFormat,
    /// A texture belongs to a D3D11 device other than the encoder's Graphics.
    #[error("video frame texture belongs to a different D3D11 device")]
    TextureDeviceMismatch,
    /// NV12 conversion or scaling failed.
    #[error("failed to convert the video frame texture to NV12")]
    TextureConversionFailed,
    /// The frame and texture dimensions do not match the encoder.
    #[error("video frame dimensions do not match the encoder")]
    TextureSizeMismatch,
    /// FFmpeg could not allocate an `AVFrame`.
    #[error("failed to allocate an FFmpeg frame")]
    CreateFrame,
    /// FFmpeg could not retain a hardware-frame context.
    #[error("failed to reference the encoder hardware-frame context")]
    ReferenceHardwareFrames,
    /// FFmpeg could not map a D3D11 frame into a QSV frame.
    #[error("failed to map the D3D11 frame to QSV")]
    MapHardwareFrame,
    /// FFmpeg could not create the buffer that owns frame data.
    #[error("failed to create the FFmpeg frame buffer")]
    CreateFrameBuffer,
    /// FFmpeg rejected the submitted frame.
    #[error("FFmpeg rejected the video frame")]
    SendFrame,
    /// FFmpeg failed while reading encoded packets.
    #[error("failed to read an encoded packet")]
    ReadPacket,
    /// FFmpeg failed while flushing the encoder.
    #[error("failed to flush the encoder")]
    Flush,
}

/// Configuration for one encoder stream.
///
/// Bitrates are expressed in bits per second. Dimensions must be even because
/// all supported pixel formats use 4:2:0 chroma subsampling. The rate-control
/// range is used as a ceiling and floor by the backend; changing it through
/// [`VideoEncoder::set_rates`] does not resize the stream.
///
/// ```no_run
/// use nictus_codec::{
///     VideoCodec, VideoCodecId, VideoCodecType, VideoEncoderOptions,
/// };
///
/// let options = VideoEncoderOptions {
///     codec: VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::AVC)),
///     width: 1280,
///     height: 720,
///     fps: 30,
///     bitrate: 2_000_000,
///     max_bitrate: 4_000_000,
///     min_bitrate: 500_000,
/// };
/// # let _ = options;
/// ```
#[derive(Debug, Clone)]
pub struct VideoEncoderOptions {
    /// Codec implementation to instantiate.
    pub codec: VideoCodec,
    /// Encoded width in pixels. Must be a non-zero even value.
    pub width: u32,
    /// Encoded height in pixels. Must be a non-zero even value.
    pub height: u32,
    /// Target frame rate in frames per second.
    pub fps: u8,
    /// Target bitrate in bits per second.
    pub bitrate: u32,
    /// Maximum bitrate in bits per second. Must be at least `bitrate`.
    pub max_bitrate: u32,
    /// Minimum bitrate in bits per second. Must not exceed `bitrate`.
    pub min_bitrate: u32,
}

impl VideoEncoderOptions {
    fn validate(&self) -> Result<(), VideoEncoderError> {
        if self.width == 0
            || self.height == 0
            || self.width > i32::MAX as u32
            || self.height > i32::MAX as u32
            || !self.width.is_multiple_of(2)
            || !self.height.is_multiple_of(2)
        {
            return Err(VideoEncoderError::InvalidDimensions);
        }

        if self.fps == 0 {
            return Err(VideoEncoderError::InvalidFrameRate);
        }

        if self.bitrate == 0
            || self.min_bitrate == 0
            || self.min_bitrate > self.bitrate
            || self.max_bitrate < self.min_bitrate
            || self.max_bitrate < self.bitrate
        {
            return Err(VideoEncoderError::InvalidBitrate);
        }

        Ok(())
    }
}

impl VideoCodec {
    /// Returns the FFmpeg options used for one encoder implementation.
    ///
    /// The defaults favor bounded latency and predictable rate control:
    /// lookahead is disabled, low-delay/zero-latency modes are requested, and
    /// the backend is encouraged to emit an IDR when possible. The returned
    /// slice is static and can be inspected without allocating.
    ///
    /// ```
    /// use nictus_codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Nvidia(
    ///     VideoCodecType::Encoder(VideoCodecId::AVC),
    /// );
    /// let options = codec.encoder_options();
    ///
    /// assert!(
    ///     options
    ///         .iter()
    ///         .any(|(key, value)| *key == "preset" && *value == "p4")
    /// );
    /// ```
    pub fn encoder_options(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::AVC)) => &[
                ("preset", "p4"),
                ("tune", "ull"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("rc", "cbr"),
                ("rc-lookahead", "0"),
                ("forced-idr", "1"),
                ("strict_gop", "1"),
                ("spatial-aq", "1"),
                ("temporal-aq", "1"),
                ("aq-strength", "8"),
                ("multipass", "qres"),
                ("profile", "high"),
                ("coder", "cabac"),
            ],
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[
                ("preset", "p4"),
                ("tune", "ull"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("rc", "cbr"),
                ("rc-lookahead", "0"),
                ("forced-idr", "1"),
                ("strict_gop", "1"),
                ("spatial-aq", "1"),
                ("temporal-aq", "1"),
                ("aq-strength", "8"),
                ("multipass", "qres"),
            ],
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::HEVC)) => &[
                ("preset", "p4"),
                ("tune", "ull"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("rc", "cbr"),
                ("rc-lookahead", "0"),
                ("forced-idr", "1"),
                ("strict_gop", "1"),
                ("spatial-aq", "1"),
                ("temporal-aq", "1"),
                ("aq-strength", "8"),
                ("multipass", "qres"),
                ("profile", "main"),
            ],
            Self::Qsv(VideoCodecType::Encoder(VideoCodecId::AVC)) => &[
                ("preset", "veryfast"),
                ("async_depth", "1"),
                ("forced_idr", "1"),
                ("look_ahead", "0"),
                ("profile", "high"),
            ],
            Self::Qsv(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[
                ("preset", "veryfast"),
                ("async_depth", "1"),
                ("forced_idr", "1"),
            ],
            Self::Qsv(VideoCodecType::Encoder(VideoCodecId::HEVC)) => &[
                ("preset", "veryfast"),
                ("async_depth", "1"),
                ("forced_idr", "1"),
                ("low_delay_brc", "1"),
                ("profile", "main"),
            ],
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::AVC)) => &[
                ("profile", "high"),
                ("coder", "cabac"),
                ("preset", "ultrafast"),
                ("tune", "zerolatency"),
            ],
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[("speed", "10")],
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::HEVC)) => &[
                ("preset", "ultrafast"),
                ("tune", "zerolatency"),
                ("profile", "main"),
            ],
        }
    }
}

// This descriptor is the ownership payload for an FFmpeg AVBufferRef. Its
// leading fields deliberately match AVD3D11FrameDescriptor:
//
//   ID3D11Texture2D *texture;
//   intptr_t index;
//
// FFmpeg reads those two fields directly when it consumes AV_PIX_FMT_D3D11.
// The Arc is an opaque Rust-owned tail that must remain alive until FFmpeg
// invokes `texture_owner_free`; it is never exposed to FFmpeg as a Rust value.
#[repr(C)]
struct D3D11FrameDescriptor {
    texture: *mut c_void,
    index: isize,
    owner: Arc<Texture>,
}

unsafe extern "C" fn texture_owner_free(_opaque: *mut c_void, data: *mut u8) {
    if !data.is_null() {
        // FFmpeg invokes this callback after its final frame reference is gone.
        unsafe {
            drop(Box::from_raw(data.cast::<D3D11FrameDescriptor>()));
        }
    }
}

enum MultipleEncoder {
    Fallback(FallbackEncoder),
    Nvidia(NvidiaEncoder),
    Qsv(QsvEncoder),
}

impl MultipleEncoder {
    fn new(
        options: &VideoEncoderOptions,
        graphics: Arc<Graphics>,
    ) -> Result<Self, VideoEncoderError> {
        options.validate()?;

        let name = CString::new(options.codec.codec_name()).expect("codec names contain no nul");
        let codec = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        if codec.is_null() {
            return Err(VideoEncoderError::CodecNotFound);
        }

        Ok(match options.codec {
            VideoCodec::Fallback(_) => Self::Fallback(FallbackEncoder::new(codec, options)?),
            VideoCodec::Nvidia(_) => Self::Nvidia(NvidiaEncoder::new(codec, graphics, options)?),
            VideoCodec::Qsv(_) => Self::Qsv(QsvEncoder::new(codec, graphics, options)?),
        })
    }
}

/// One stateful encoder for a single video stream.
///
/// The concrete backend is selected from [`VideoEncoderOptions::codec`]. A
/// value owns all native FFmpeg resources and releases them on drop. It is
/// `Send` so a session can move it to its encoder thread, but it is not
/// `Sync`; calls that submit frames, poll packets, or change rates require
/// exclusive access.
pub struct VideoEncoder {
    options: VideoEncoderOptions,
    encoder: MultipleEncoder,
}

impl VideoEncoder {
    /// Creates one stateful encoder backend for a single video stream.
    ///
    /// The encoder owns its FFmpeg codec context and packet buffer. The
    /// supplied [`Graphics`] is retained by hardware implementations so
    /// D3D11 resources remain valid for the lifetime of the encoder. A
    /// software fallback still accepts the graphics value because the public
    /// frame type is shared by all implementations.
    ///
    /// The dimensions must be non-zero even numbers, the frame rate must be
    /// non-zero, and the bitrate range must satisfy:
    ///
    /// ```text
    /// min_bitrate <= bitrate <= max_bitrate
    /// ```
    ///
    /// Use [`RuntimeCodecProbe`](crate::RuntimeCodecProbe) when the caller does
    /// not know whether a hardware backend is available. Constructing an
    /// unsupported implementation returns an error rather than silently
    /// selecting another codec family.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use hal::Graphics;
    /// use nictus_codec::{
    ///     VideoCodec, VideoCodecId, VideoCodecType, VideoEncoder, VideoEncoderOptions,
    /// };
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let graphics = Arc::new(Graphics::new()?);
    /// let encoder = VideoEncoder::new(
    ///     VideoEncoderOptions {
    ///         codec: VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::AVC)),
    ///         width: 1920,
    ///         height: 1080,
    ///         fps: 60,
    ///         bitrate: 6_000_000,
    ///         max_bitrate: 12_000_000,
    ///         min_bitrate: 1_000_000,
    ///     },
    ///     graphics,
    /// )?;
    /// # let _ = encoder;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(
        options: VideoEncoderOptions,
        graphics: Arc<Graphics>,
    ) -> Result<Self, VideoEncoderError> {
        Ok(Self {
            encoder: MultipleEncoder::new(&options, graphics)?,
            options,
        })
    }

    /// Submits one frame and returns whether FFmpeg accepted it.
    ///
    /// A `Poll::Ready(())` means the frame was accepted. `Poll::Pending` means
    /// FFmpeg is temporarily unable to accept another input frame, usually
    /// because encoded output was not drained soon enough. The input is
    /// consumed either way. Callers are expected to drain
    /// [`next_packet`](Self::next_packet) promptly; the SDK adapter reports
    /// `Pending` as a resource-exhaustion error instead of silently treating
    /// the rejected frame as encoded.
    ///
    /// The frame dimensions must match the encoder configuration. Hardware
    /// backends accept NV12 [`crate::VideoFramePayload::D3D11Texture`] frames
    /// and retain their texture owner through FFmpeg until encoding completes.
    /// The software fallback accepts I420
    /// [`crate::VideoFramePayload::Software`] frames and can also download a
    /// supported D3D11 texture into I420.
    ///
    /// ```no_run
    /// # use std::task::Poll;
    /// # use nictus_codec::{VideoEncoder, VideoFrame};
    /// # fn example(encoder: &mut VideoEncoder, frame: VideoFrame)
    /// # -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Pending = encoder.encode(frame)? {
    ///     // Drain output before the next source frame.
    ///     while let Poll::Ready(packet) = encoder.next_packet()? {
    ///         let _encoded = packet.bytes();
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn encode(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        if input.width == 0 || input.height == 0 {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        if input.width != self.options.width || input.height != self.options.height {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        match &mut self.encoder {
            MultipleEncoder::Fallback(codec) => codec.encode(input),
            MultipleEncoder::Nvidia(codec) => codec.encode(input),
            MultipleEncoder::Qsv(codec) => codec.encode(input),
        }
    }

    /// Polls the next encoded packet.
    ///
    /// The returned [`PacketRef`] borrows the encoder's reusable packet. Drain
    /// packets until this method returns `Poll::Pending`; retaining a
    /// `PacketRef` prevents the encoder from being borrowed mutably again.
    pub fn next_packet(&mut self) -> Result<Poll<PacketRef<'_>>, VideoEncoderError> {
        match &mut self.encoder {
            MultipleEncoder::Fallback(codec) => codec.next_packet(),
            MultipleEncoder::Nvidia(codec) => codec.next_packet(),
            MultipleEncoder::Qsv(codec) => codec.next_packet(),
        }
    }

    /// Updates the active bitrate, maximum bitrate, and frame-rate target.
    ///
    /// The values are applied to the existing FFmpeg codec context without
    /// rebuilding the hardware device or encoder. The public configuration is
    /// updated only after the backend accepts the new values, so a rejected
    /// update leaves the encoder in its previous state. The configured
    /// `min_bitrate` remains the lower bound.
    ///
    /// `fps` is a target used by FFmpeg rate control. It does not by itself
    /// drop source frames; the caller remains responsible for source-level
    /// frame pacing and backpressure.
    ///
    /// ```no_run
    /// # use nictus_codec::VideoEncoder;
    /// # fn tune(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// encoder.set_rates(2_000_000, 4_000_000, 30)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_rates(
        &mut self,
        bitrate: u32,
        max_bitrate: u32,
        fps: u32,
    ) -> Result<(), VideoEncoderError> {
        if bitrate == 0
            || bitrate < self.options.min_bitrate
            || max_bitrate < self.options.min_bitrate
            || max_bitrate < bitrate
        {
            return Err(VideoEncoderError::InvalidBitrate);
        }

        if fps == 0 {
            return Err(VideoEncoderError::InvalidFrameRate);
        }

        let fps = fps.min(u8::MAX as u32);

        match &mut self.encoder {
            MultipleEncoder::Fallback(codec) => codec.set_rates(bitrate, max_bitrate, fps)?,
            MultipleEncoder::Nvidia(codec) => codec.set_rates(bitrate, max_bitrate, fps)?,
            MultipleEncoder::Qsv(codec) => codec.set_rates(bitrate, max_bitrate, fps)?,
        };

        self.options.bitrate = bitrate;
        self.options.max_bitrate = max_bitrate;
        self.options.fps = fps as u8;

        Ok(())
    }

    /// Signals end-of-input so FFmpeg can flush delayed packets.
    ///
    /// Keep polling [`next_packet`](Self::next_packet) after flushing. This
    /// method may be called only when no frame is being submitted concurrently;
    /// `VideoEncoder` is intentionally not `Sync`.
    pub fn flush(&mut self) -> Result<(), VideoEncoderError> {
        match &mut self.encoder {
            MultipleEncoder::Fallback(codec) => codec.flush(),
            MultipleEncoder::Nvidia(codec) => codec.flush(),
            MultipleEncoder::Qsv(codec) => codec.flush(),
        }
    }
}
