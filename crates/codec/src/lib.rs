#![cfg(windows)]
#![warn(missing_docs)]
#![warn(unsafe_op_in_unsafe_fn)]

//! Low-latency video encoding for D3D11 textures and system memory.
//!
//! Hardware encoding accepts NV12 `ID3D11Texture2D` surfaces directly. Each
//! hardware [`VideoFrame`] holds a strong [`Arc`] reference to its texture. The
//! encoder transfers that reference into an FFmpeg `AVBufferRef`, so the
//! texture remains alive until FFmpeg and the hardware encoder have consumed
//! it. Software encoding accepts a shared YUV420P byte buffer with explicit
//! row strides.
//!
//! Runtime codec probing prefers NVIDIA NVENC, then Intel QSV, and finally a
//! software FFmpeg fallback. The crate targets Windows.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use nictus_codec::{
//!     VideoCodecId,
//!     VideoCodec,
//!     VideoCodecType,
//!     VideoEncoder,
//!     VideoEncoderOptions,
//!     VideoFrame,
//!     VideoFramePayload,
//!     VideoFrameType,
//! };
//! use windows::Win32::Graphics::Direct3D11::{
//!     ID3D11Device,
//!     ID3D11Texture2D,
//! };
//! use std::task::Poll;
//!
//! fn encode_one(
//!     device: ID3D11Device,
//!     texture: Arc<ID3D11Texture2D>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut encoder = VideoEncoder::new(VideoEncoderOptions {
//!         device,
//!         codec: VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::H264)),
//!         width: 1920,
//!         height: 1080,
//!         fps: 60,
//!         bitrate: 12_000_000,
//!         max_bitrate: 15_000_000,
//!         min_bitrate: 6_000_000,
//!     })?;
//!
//!     let _accepted = encoder.encode(VideoFrame {
//!         ty: VideoFrameType::KeyFrame,
//!         width: 1920,
//!         height: 1080,
//!         timestamp_us: 0,
//!         payload: VideoFramePayload::D3D11Texture {
//!             texture,
//!             array_index: 0,
//!         },
//!     })?;
//!
//!     loop {
//!         match encoder.next_packet()? {
//!             Poll::Ready(packet) => {
//!                 let _encoded_bytes = packet.bytes();
//!             }
//!             Poll::Pending => break,
//!         }
//!     }
//!
//!     Ok(())
//! }
//! ```

pub mod encoder;

use std::{ffi::CString, marker::PhantomData, ptr::null_mut, str::FromStr, sync::Arc};

use ffmpeg_sys_next::{
    AV_PKT_FLAG_KEY, AVDictionary, AVFrame, AVPacket, av_dict_free, av_dict_set, av_frame_alloc,
    av_frame_free, av_packet_unref, avcodec_alloc_context3, avcodec_find_decoder_by_name,
    avcodec_find_encoder_by_name, avcodec_free_context, avcodec_open2,
};

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub use encoder::{VideoEncoder, VideoEncoderError, VideoEncoderOptions};

/// Whether a frame must be encoded independently or may reference earlier frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFrameType {
    /// Force an IDR/key frame.
    KeyFrame,
    /// Allow the encoder to emit a predicted frame.
    Delta,
}

/// Storage for one low-latency video frame.
///
/// Hardware textures use NV12. Software frames use YUV420P/I420.
pub enum VideoFramePayload {
    /// An NV12 D3D11 texture.
    D3D11Texture {
        /// Strong reference to the NV12 texture.
        texture: Arc<ID3D11Texture2D>,
        /// Texture-array slice containing the image.
        array_index: u32,
    },
    /// A software YUV420P/I420 image in system memory.
    Software {
        /// Contiguous YUV420P storage.
        ///
        /// The plane order is Y, U, then V. Each plane starts immediately after
        /// the previous plane's final padded row.
        data: Arc<[u8]>,
        /// Byte stride of the Y, U, and V planes.
        ///
        /// The Y stride must be at least `width`; each chroma stride must be at
        /// least `width / 2`. NV12 is not accepted.
        strides: [u32; 3],
    },
}

/// One input frame for [`VideoEncoder`].
///
/// Payload storage remains owned by the caller; hardware submissions retain an
/// additional texture reference until FFmpeg finishes with the frame.
///
/// ```
/// use std::sync::Arc;
///
/// use nictus_codec::{VideoFrame, VideoFramePayload, VideoFrameType};
/// use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
///
/// fn frame(texture: Arc<ID3D11Texture2D>) -> VideoFrame {
///     VideoFrame {
///         ty: VideoFrameType::Delta,
///         width: 1920,
///         height: 1080,
///         timestamp_us: 16_667,
///         payload: VideoFramePayload::D3D11Texture {
///             texture,
///             array_index: 0,
///         },
///     }
/// }
/// ```
pub struct VideoFrame {
    /// Requested frame type.
    pub ty: VideoFrameType,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Presentation timestamp in microseconds.
    pub timestamp_us: u64,
    /// Consumable frame payload.
    pub payload: VideoFramePayload,
}

/// Video codec exposed by this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodecId {
    /// AOMedia AV1.
    AV1,
    /// ITU-T H.264/AVC.
    H264,
}

/// Whether a codec identifier is used for encoding or decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodecType {
    /// Encoding direction.
    Encoder(VideoCodecId),
    /// Decoding direction.
    Decoder(VideoCodecId),
}

/// One FFmpeg codec implementation and its hardware family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    /// NVIDIA CUDA/NVENC implementation.
    Nvidia(VideoCodecType),
    /// Intel Quick Sync Video implementation.
    Qsv(VideoCodecType),
    /// Software FFmpeg fallback.
    Fallback(VideoCodecType),
}

impl VideoCodec {
    /// Returns the fixed low-latency FFmpeg options for this implementation.
    ///
    /// ```
    /// use nictus_codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Nvidia(
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
    /// );
    /// let options = codec.codec_options();
    ///
    /// assert!(
    ///     options
    ///         .iter()
    ///         .any(|(key, value)| *key == "preset" && *value == "p4")
    /// );
    ///
    /// let decoder = VideoCodec::Nvidia(
    ///     VideoCodecType::Decoder(VideoCodecId::H264),
    /// );
    /// assert!(
    ///     decoder
    ///         .codec_options()
    ///         .iter()
    ///         .any(|(key, value)| *key == "flags" && *value == "low_delay")
    /// );
    /// ```
    pub fn codec_options(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::H264)) => &[
                ("preset", "p4"),
                ("tune", "ll"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("r", "cbr"),
                ("rc-lookahead", "0"),
                ("forced-idr", "1"),
                ("strict_gop", "1"),
                ("spatial-aq", "1"),
                ("temporal-aq", "1"),
                ("aq-strength", "8"),
                ("multipass", "qres"),
                ("profile", "high"),
                ("coder", "caba"),
            ],
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[
                ("preset", "p4"),
                ("tune", "ll"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("r", "cbr"),
                ("rc-lookahead", "0"),
                ("forced-idr", "1"),
                ("strict_gop", "1"),
                ("spatial-aq", "1"),
                ("temporal-aq", "1"),
                ("aq-strength", "8"),
                ("multipass", "qres"),
            ],
            Self::Qsv(VideoCodecType::Encoder(VideoCodecId::H264)) => &[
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
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::H264)) => &[
                ("profile", "high"),
                ("coder", "caba"),
                ("preset", "ultrafast"),
                ("tune", "zerolatency"),
            ],
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[("speed", "10")],
            Self::Nvidia(VideoCodecType::Decoder(_)) => &[
                ("flags", "low_delay"),
                ("deint", "weave"),
                ("surfaces", "4"),
            ],
            Self::Qsv(VideoCodecType::Decoder(_)) => &[
                ("flags", "low_delay"),
                ("async_depth", "1"),
                ("gpu_copy", "on"),
            ],
            Self::Fallback(VideoCodecType::Decoder(VideoCodecId::H264)) => {
                &[("flags", "low_delay"), ("skip_gray", "1")]
            }
            Self::Fallback(VideoCodecType::Decoder(VideoCodecId::AV1)) => {
                &[("flags", "low_delay"), ("max_frame_delay", "1")]
            }
        }
    }

    /// Returns the codec direction and identifier.
    ///
    /// ```
    /// use nictus_codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Fallback(
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
    /// );
    ///
    /// assert_eq!(
    ///     codec.ty(),
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
    /// );
    /// ```
    pub fn ty(&self) -> VideoCodecType {
        match *self {
            Self::Nvidia(ty) => ty,
            Self::Qsv(ty) => ty,
            Self::Fallback(ty) => ty,
        }
    }

    /// Returns the FFmpeg name for this implementation.
    ///
    /// ```
    /// use nictus_codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Nvidia(
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
    /// );
    ///
    /// assert_eq!(codec.codec_name(), "h264_nvenc");
    /// ```
    pub fn codec_name(&self) -> &'static str {
        match self {
            Self::Nvidia(ty) => match ty {
                VideoCodecType::Decoder(id) => match id {
                    VideoCodecId::AV1 => "av1_cuvid",
                    VideoCodecId::H264 => "h264_cuvid",
                },
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_nvenc",
                    VideoCodecId::H264 => "h264_nvenc",
                },
            },
            Self::Qsv(ty) => match ty {
                VideoCodecType::Decoder(id) => match id {
                    VideoCodecId::AV1 => "av1_qsv",
                    VideoCodecId::H264 => "h264_qsv",
                },
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_qsv",
                    VideoCodecId::H264 => "h264_qsv",
                },
            },
            Self::Fallback(ty) => match ty {
                VideoCodecType::Decoder(id) => match id {
                    VideoCodecId::AV1 => "libdav1d",
                    VideoCodecId::H264 => "h264",
                },
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "librav1e",
                    VideoCodecId::H264 => "libx264",
                },
            },
        }
    }
}

/// Probes FFmpeg codec implementations available on the current machine.
///
/// The probe opens each candidate context rather than trusting only the
/// registry. NVIDIA and QSV candidates are attempted first. When none can be
/// opened, the software fallback is returned unconditionally.
pub struct RuntimeCodecProbe;

impl RuntimeCodecProbe {
    /// Returns the usable implementations for one codec direction.
    ///
    /// ```no_run
    /// use nictus_codec::{RuntimeCodecProbe, VideoCodecId, VideoCodecType};
    ///
    /// let codecs = RuntimeCodecProbe::probe(
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
    /// );
    ///
    /// assert!(!codecs.is_empty());
    /// ```
    pub fn probe(ty: VideoCodecType) -> Vec<VideoCodec> {
        let mut items = Vec::with_capacity(10);

        for item in [VideoCodec::Nvidia(ty), VideoCodec::Qsv(ty)] {
            let name = CString::from_str(item.codec_name()).unwrap();

            let codec = match item.ty() {
                VideoCodecType::Decoder(_) => unsafe {
                    avcodec_find_decoder_by_name(name.as_ptr())
                },
                VideoCodecType::Encoder(_) => unsafe {
                    avcodec_find_encoder_by_name(name.as_ptr())
                },
            };

            if codec.is_null() {
                continue;
            }

            let mut context = unsafe { avcodec_alloc_context3(codec) };
            if context.is_null() {
                continue;
            }

            if unsafe { avcodec_open2(context, codec, null_mut()) } == 0 {
                items.push(item);
            }

            unsafe {
                avcodec_free_context(&mut context);
            }
        }

        if items.is_empty() {
            items.push(VideoCodec::Fallback(ty));
        }

        items
    }
}

struct AVOptions(*mut AVDictionary);

impl AVOptions {
    fn new() -> Self {
        Self(std::ptr::null_mut())
    }

    fn as_mut_raw(&mut self) -> *mut *mut AVDictionary {
        &mut self.0
    }

    fn insert(&mut self, key: &str, value: &str) {
        let key = CString::new(key).unwrap();
        let value = CString::new(value).unwrap();

        unsafe {
            av_dict_set(&mut self.0, key.as_ptr(), value.as_ptr(), 0);
        }
    }
}

impl Drop for AVOptions {
    fn drop(&mut self) {
        unsafe {
            av_dict_free(&mut self.0);
        }
    }
}

struct TypedAVFrame(*mut AVFrame);

impl TypedAVFrame {
    fn new() -> Option<Self> {
        let ptr = unsafe { av_frame_alloc() };
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn frame_mut(&mut self) -> &mut AVFrame {
        unsafe { &mut *self.0 }
    }

    fn frame(&self) -> &AVFrame {
        unsafe { &*self.0 }
    }

    fn as_ptr(&self) -> *mut AVFrame {
        self.0
    }
}

impl Drop for TypedAVFrame {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                av_frame_free(&mut self.0);
            }
        }
    }
}

/// A borrowed encoded packet.
///
/// The packet remains valid only while this value and the originating
/// [`VideoEncoder`] coexist. Dropping it releases the FFmpeg packet payload.
pub struct PacketRef<'a> {
    ptr: *mut AVPacket,
    _encoder: PhantomData<&'a mut VideoEncoder>,
}

impl<'a> PacketRef<'a> {
    pub(crate) fn from_raw(ptr: *mut AVPacket) -> Self {
        assert!(!ptr.is_null());

        Self {
            ptr,
            _encoder: PhantomData,
        }
    }

    /// Returns the encoded bytes.
    ///
    /// ```
    /// # use nictus_codec::{PacketRef, VideoEncoder};
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let bytes = packet.bytes();
    ///     assert!(bytes.len() <= 8 * 1024 * 1024);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn bytes(&self) -> &[u8] {
        let packet = unsafe { &*self.ptr };
        if packet.size == 0 {
            return &[];
        }

        unsafe { std::slice::from_raw_parts(packet.data, packet.size as usize) }
    }

    /// Returns whether the packet is a key frame.
    ///
    /// ```
    /// # use nictus_codec::VideoEncoder;
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let _is_keyframe = packet.is_keyframe();
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_keyframe(&self) -> bool {
        let packet = unsafe { &*self.ptr };
        packet.flags & AV_PKT_FLAG_KEY != 0
    }

    /// Returns the packet timestamp in the encoder time base.
    ///
    /// ```
    /// # use nictus_codec::VideoEncoder;
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let _pts = packet.pts();
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn pts(&self) -> i64 {
        unsafe { (*self.ptr).pts }
    }
}

impl Drop for PacketRef<'_> {
    fn drop(&mut self) {
        unsafe {
            av_packet_unref(self.ptr);
        }
    }
}
