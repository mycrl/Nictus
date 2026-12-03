#![cfg(windows)]
#![warn(missing_docs)]
#![warn(unsafe_op_in_unsafe_fn)]

//! Shared media frames and low-latency video encoding/decoding for D3D11
//! textures and system memory.
//!
//! Hardware encoding accepts NV12 [`Texture`] surfaces from `nictus-hal`.
//! Software encoding accepts a shared YUV420P byte buffer with explicit row
//! strides or downloads a D3D11 texture into I420 through `nictus-hal`. This
//! crate never performs direct D3D11 COM operations.
//!
//! Runtime probing reports FFmpeg encoder availability without creating an
//! encoder context. Hardware compatibility is validated when an encoder is
//! opened on the shared `Graphics` device. The crate targets Windows.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use hal::{Graphics, Texture};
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
//! use std::task::Poll;
//!
//! fn encode_one(
//!     texture: Arc<Texture>,
//!     graphics: Arc<Graphics>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut encoder = VideoEncoder::new(VideoEncoderOptions {
//!         codec: VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::H264)),
//!         width: 1920,
//!         height: 1080,
//!         fps: 60,
//!         bitrate: 12_000_000,
//!         max_bitrate: 15_000_000,
//!         min_bitrate: 6_000_000,
//!     }, graphics)?;
//!
//!     let _accepted = encoder.encode(VideoFrame {
//!         ty: VideoFrameType::Key,
//!         width: 1920,
//!         height: 1080,
//!         timestamp_us: 0,
//!         rtp_timestamp: 0,
//!         payload: VideoFramePayload::D3D11Texture {
//!             texture,
//!             array_index: 0,
//!         },
//!     })?;
//!
//!     loop {
//!         match encoder.next_packet()? {
//!             Poll::Ready(Some(packet)) => {
//!                 let _encoded_bytes = packet.bytes();
//!             }
//!             Poll::Ready(None) | Poll::Pending => break,
//!         }
//!     }
//!
//!     Ok(())
//! }
//! ```

/// FFmpeg-backed video encoder implementations.
pub mod encoder;

use std::{
    collections::HashMap,
    ffi::CString,
    marker::PhantomData,
    sync::{Arc, OnceLock},
};

use ffmpeg_sys_next::{
    AV_PKT_FLAG_KEY, AVDictionary, AVFrame, AVPacket, av_dict_free, av_dict_set, av_frame_alloc,
    av_frame_free, av_frame_unref, av_log_set_callback, av_packet_unref,
};

use hal::Texture;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

pub use encoder::{VideoEncoder, VideoEncoderError, VideoEncoderOptions};

/// A video codec identity exposed by this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoCodecId {
    /// AOMedia AV1.
    #[serde(rename = "av1")]
    AV1,
    /// ITU-T H.264/AVC.
    #[serde(rename = "h264")]
    H264,
}

/// Whether a frame must be encoded independently or may reference earlier frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFrameType {
    /// Force an IDR/key frame.
    Key,
    /// Allow the encoder to emit a predicted frame.
    Delta,
}

/// Storage for one video frame.
///
/// Hardware textures use BGRA, RGBA, or NV12. Software frames use contiguous
/// YUV420P/I420.
#[derive(Clone)]
pub enum VideoFramePayload {
    /// A D3D11 texture that the encoder can consume directly or convert.
    D3D11Texture {
        /// Strong reference to the source texture.
        texture: Arc<Texture>,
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
        /// least `width / 2`.
        strides: [u32; 3],
    },
}

/// One input or decoded video frame.
///
/// Payload storage remains owned by the frame. Hardware submissions retain an
/// additional texture reference until every encoder consumer releases it.
///
/// ```
/// use std::sync::Arc;
///
/// use hal::Texture;
/// use nictus_codec::{VideoFrame, VideoFrameType};
///
/// fn frame(texture: Arc<Texture>) -> VideoFrame {
///     VideoFrame::d3d11(
///         VideoFrameType::Delta,
///         texture,
///         0,
///         1920,
///         1080,
///         16_667,
///         1_500,
///     )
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
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Frame payload.
    pub payload: VideoFramePayload,
}

impl VideoFrame {
    /// Creates a D3D11-backed frame.
    ///
    /// Hardware encoders require NV12 at the configured output size. The
    /// software fallback can also download other supported texture formats.
    pub fn d3d11(
        ty: VideoFrameType,
        texture: Arc<Texture>,
        array_index: u32,
        width: u32,
        height: u32,
        timestamp_us: u64,
        rtp_timestamp: u32,
    ) -> Self {
        Self {
            ty,
            width,
            height,
            timestamp_us,
            rtp_timestamp,
            payload: VideoFramePayload::D3D11Texture {
                texture,
                array_index,
            },
        }
    }

    /// Creates a contiguous YUV420P/I420 frame.
    ///
    /// The encoder validates plane strides and payload length when the frame
    /// is submitted.
    pub fn i420(
        ty: VideoFrameType,
        data: Arc<[u8]>,
        strides: [u32; 3],
        width: u32,
        height: u32,
        timestamp_us: u64,
        rtp_timestamp: u32,
    ) -> Self {
        Self {
            ty,
            width,
            height,
            timestamp_us,
            rtp_timestamp,
            payload: VideoFramePayload::Software { data, strides },
        }
    }
}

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

/// Whether a codec identifier is used for encoding or decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodecType {
    /// Encoding direction.
    Encoder(VideoCodecId),
}

/// One FFmpeg codec implementation and its hardware family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    /// NVIDIA NVENC implementation using D3D11 interop.
    Nvidia(VideoCodecType),
    /// Intel Quick Sync Video implementation.
    Qsv(VideoCodecType),
    /// Software FFmpeg fallback.
    Fallback(VideoCodecType),
}

impl VideoCodec {
    /// Returns fixed FFmpeg options for an encoder implementation.
    ///
    ///
    /// ```
    /// use nictus_codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Nvidia(
    ///     VideoCodecType::Encoder(VideoCodecId::H264),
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
            Self::Nvidia(VideoCodecType::Encoder(VideoCodecId::H264)) => &[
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
                ("coder", "cabac"),
                ("preset", "ultrafast"),
                ("tune", "zerolatency"),
            ],
            Self::Fallback(VideoCodecType::Encoder(VideoCodecId::AV1)) => &[("speed", "10")],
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
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_nvenc",
                    VideoCodecId::H264 => "h264_nvenc",
                },
            },
            Self::Qsv(ty) => match ty {
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_qsv",
                    VideoCodecId::H264 => "h264_qsv",
                },
            },
            Self::Fallback(ty) => match ty {
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "librav1e",
                    VideoCodecId::H264 => "libx264",
                },
            },
        }
    }
}

/// Probes FFmpeg encoder implementations available on the current machine.
///
/// Implementations are returned in preference order: NVIDIA, Intel QSV, then
/// software fallback. Each candidate is actually opened with the supplied
/// `Graphics` device and a standard probe configuration, so registered encoders
/// without usable hardware are excluded.
///
/// ```no_run
/// use nictus_codec::{RuntimeCodecProbe, VideoCodecId, VideoCodecType};
/// use std::sync::Arc;
/// use hal::Graphics;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let graphics = Arc::new(Graphics::new()?);
/// let probe = RuntimeCodecProbe::new(graphics);
/// let codecs = probe.probe(
///     VideoCodecType::Encoder(VideoCodecId::H264),
/// );
///
/// assert!(!codecs.is_empty());
/// # Ok(())
/// # }
/// ```
pub struct RuntimeCodecProbe {
    graphics: Arc<hal::Graphics>,
}

type ProbeCache = Mutex<HashMap<(VideoCodecType, usize), Vec<VideoCodec>>>;

static PROBE_CACHE: OnceLock<ProbeCache> = OnceLock::new();

impl RuntimeCodecProbe {
    /// Creates a probe bound to one shared graphics device.
    pub fn new(graphics: Arc<hal::Graphics>) -> Self {
        Self { graphics }
    }

    /// Returns the usable encoder implementations for one codec direction.
    pub fn probe(&self, ty: VideoCodecType) -> Vec<VideoCodec> {
        let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (ty, Arc::as_ptr(&self.graphics) as usize);
        if let Some(codecs) = cache.lock().get(&key) {
            return codecs.clone();
        }

        let codecs = self.probe_uncached(ty);
        cache.lock().insert(key, codecs.clone());
        codecs
    }

    fn probe_uncached(&self, ty: VideoCodecType) -> Vec<VideoCodec> {
        let mut codecs = Vec::with_capacity(3);
        for codec in [
            VideoCodec::Nvidia(ty),
            VideoCodec::Qsv(ty),
            VideoCodec::Fallback(ty),
        ] {
            let options = VideoEncoderOptions {
                codec,
                width: 1280,
                height: 720,
                fps: 30,
                bitrate: 2_000_000,
                max_bitrate: 3_000_000,
                min_bitrate: 1_000_000,
            };

            if VideoEncoder::new(options, self.graphics.clone()).is_ok() {
                codecs.push(codec);
            }
        }

        codecs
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
    fn new_ok_else<E, T: FnOnce() -> E>(func: T) -> Result<Self, E> {
        let ptr = unsafe { av_frame_alloc() };
        if ptr.is_null() {
            Err(func())
        } else {
            Ok(Self(ptr))
        }
    }

    fn as_mut(&mut self) -> &mut AVFrame {
        unsafe { &mut *self.0 }
    }

    fn as_ref(&self) -> &AVFrame {
        unsafe { &*self.0 }
    }

    fn as_ptr(&self) -> *mut AVFrame {
        self.0
    }

    fn clear(&mut self) {
        if !self.0.is_null() {
            unsafe {
                av_frame_unref(self.0);
            }
        }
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
    /// if let Poll::Ready(Some(packet)) = encoder.next_packet()? {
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
    /// if let Poll::Ready(Some(packet)) = encoder.next_packet()? {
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
    /// if let Poll::Ready(Some(packet)) = encoder.next_packet()? {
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

mod logger {
    use std::ffi::{CStr, c_char, c_int, c_void};

    use ffmpeg_sys_next::va_list;

    #[repr(C)]
    #[derive(Debug)]
    #[allow(dead_code)]
    enum LoggerLevel {
        Panic = 0,
        Fatal = 8,
        Error = 16,
        Warn = 24,
        Info = 32,
        Verbose = 40,
        Debug = 48,
        Trace = 56,
    }

    unsafe extern "C" {
        // Write formatted data from variable argument list to sized buffer
        // Composes a string with the same text that would be printed if format was used
        // on printf, but using the elements in the variable argument list identified by
        // arg instead of additional function arguments and storing the resulting
        // content as a C string in the buffer pointed by s (taking n as the maximum
        // buffer capacity to fill).
        //
        // If the resulting string would be longer than n-1 characters, the remaining
        // characters are discarded and not stored, but counted for the value returned
        // by the function.
        //
        // Internally, the function retrieves arguments from the list identified by arg
        // as if va_arg was used on it, and thus the state of arg is likely to be
        // altered by the call.
        //
        // In any case, arg should have been initialized by va_start at some point
        // before the call, and it is expected to be released by va_end at some point
        // after the call.
        #[allow(improper_ctypes)]
        fn vsnprintf(s: *mut c_char, n: usize, format: *const c_char, args: va_list) -> c_int;
    }

    #[allow(improper_ctypes_definitions)]
    pub unsafe extern "C" fn logger_proc(
        _: *mut c_void,
        level: c_int,
        message: *const c_char,
        args: va_list,
    ) {
        let mut chars: [c_char; 1024] = [0; 1024];
        unsafe { vsnprintf(chars.as_mut_ptr(), chars.len(), message, args) };

        if let Ok(message) = unsafe { CStr::from_ptr(chars.as_ptr()) }.to_str() {
            let message = message.trim();

            match unsafe { std::mem::transmute::<c_int, LoggerLevel>(level) } {
                LoggerLevel::Verbose | LoggerLevel::Debug | LoggerLevel::Trace => {
                    tracing::debug!(target: "codec", "{message}");
                }
                LoggerLevel::Info => {
                    tracing::info!(target: "codec", "{message}");
                }
                LoggerLevel::Warn => {
                    tracing::warn!(target: "codec", "{message}");
                }
                LoggerLevel::Error | LoggerLevel::Fatal | LoggerLevel::Panic => {
                    tracing::error!(target: "codec", "{message}");
                }
            }
        }
    }
}

/// Routes FFmpeg log messages through the `tracing` `codec` target.
///
/// FFmpeg stores this callback process-wide, so installation affects every
/// encoder and probe context in the current process. Call this once
/// during runtime initialization, before codec work that may emit diagnostics.
/// Installing the callback again simply replaces the active FFmpeg logger.
///
/// The callback may run concurrently from FFmpeg worker threads. Logging must
/// therefore remain thread-safe, and callers must not assume that the callback
/// is tied to the lifetime of an individual codec instance.
///
/// ```no_run
/// nictus_codec::set_log_handler();
/// // Run codec work.
/// nictus_codec::remove_log_handler();
/// ```
pub fn set_log_handler() {
    unsafe {
        av_log_set_callback(Some(logger::logger_proc));
    }
}

/// Restores FFmpeg's default process-wide logging callback.
///
/// Call this after all codec contexts have been dropped and before a host
/// runtime uninstalls its tracing subscriber. Because FFmpeg logging is global,
/// removing the callback also affects any other FFmpeg users in the process.
pub fn remove_log_handler() {
    unsafe {
        av_log_set_callback(None);
    }
}
