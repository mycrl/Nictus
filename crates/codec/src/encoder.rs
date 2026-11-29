//! FFmpeg-backed video encoder.

use std::{
    ffi::{CString, c_void},
    mem::ManuallyDrop,
    ptr::null_mut,
    sync::Arc,
    task::Poll,
};

use ffmpeg_sys_next::{
    AV_CODEC_FLAG_LOW_DELAY, AV_FRAME_FLAG_KEY, AV_HWFRAME_MAP_READ, AV_PROFILE_H264_HIGH,
    AVBufferRef, AVCodecContext,
    AVCodecID::AV_CODEC_ID_H264,
    AVD3D11VADeviceContext, AVERROR_EOF, AVHWDeviceContext,
    AVHWDeviceType::{AV_HWDEVICE_TYPE_D3D11VA, AV_HWDEVICE_TYPE_QSV},
    AVHWFramesContext, AVPacket,
    AVPictureType::{AV_PICTURE_TYPE_I, AV_PICTURE_TYPE_NONE},
    AVPixelFormat::{AV_PIX_FMT_D3D11, AV_PIX_FMT_NV12, AV_PIX_FMT_QSV, AV_PIX_FMT_YUV420P},
    EAGAIN, ID3D11Device as FFID3D11Device, av_buffer_create, av_buffer_ref, av_buffer_unref,
    av_frame_get_buffer, av_hwdevice_ctx_alloc, av_hwdevice_ctx_create_derived,
    av_hwdevice_ctx_init, av_hwframe_ctx_alloc, av_hwframe_ctx_create_derived, av_hwframe_ctx_init,
    av_hwframe_map, av_image_copy, av_make_q, av_packet_alloc, av_packet_free,
    avcodec_alloc_context3, avcodec_find_encoder_by_name, avcodec_free_context, avcodec_open2,
    avcodec_receive_packet, avcodec_send_frame,
};

use thiserror::Error;
use windows::{
    Win32::Graphics::{
        Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D,
        },
        Dxgi::Common::DXGI_FORMAT_NV12,
    },
    core::Interface,
};

use crate::{
    AVOptions, PacketRef, TypedAVFrame, VideoCodec, VideoCodecType, VideoFrame, VideoFramePayload,
    VideoFrameType,
};

/// Failure while configuring or using a [`VideoEncoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum VideoEncoderError {
    /// FFmpeg could not allocate the D3D11 device context.
    #[error("failed to allocate the D3D11 device context")]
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
    /// The requested geometry is empty, too large, or not valid for 4:2:0 video.
    #[error("width and height must be non-zero even values representable as i32")]
    InvalidDimensions,
    /// The encoder requires a non-zero frame rate.
    #[error("frame rate must be greater than zero")]
    InvalidFrameRate,
    /// The bitrate range is empty or inconsistent.
    #[error("bitrates must be non-zero and max_bitrate must be at least min_bitrate")]
    InvalidBitrate,
    /// The frame has no payload.
    #[error("video frame has no usable payload")]
    UnsupportedFrame,
    /// A hardware encoder received a software frame or vice versa.
    #[error("encoder implementation does not accept this frame storage kind")]
    FrameKindMismatch,
    /// A software frame does not contain a valid YUV420P image.
    #[error("software frame data does not match its YUV420P dimensions and strides")]
    InvalidSoftwareFrame,
    /// The texture is not NV12.
    #[error("video frame texture must use DXGI_FORMAT_NV12")]
    UnsupportedTextureFormat,
    /// The texture belongs to a different D3D11 device.
    #[error("video frame texture belongs to a different D3D11 device")]
    TextureDeviceMismatch,
    /// The frame and texture dimensions differ or do not match the encoder.
    #[error("video frame dimensions do not match the encoder")]
    TextureSizeMismatch,
    /// FFmpeg could not allocate an `AVFrame`.
    #[error("failed to allocate an FFmpeg frame")]
    CreateFrame,
    /// FFmpeg could not retain a hardware-frame descriptor.
    #[error("failed to reference the encoder hardware-frame context")]
    ReferenceHardwareFrames,
    /// FFmpeg could not map a D3D11 frame into a QSV frame.
    #[error("failed to map the D3D11 frame to QSV")]
    MapHardwareFrame,
    /// FFmpeg could not create the buffer that owns the frame data.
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
/// Bitrates are expressed in bits per second.
#[derive(Debug, Clone)]
pub struct VideoEncoderOptions {
    /// D3D11 device shared with the input textures.
    ///
    /// Software encoders do not access this device.
    pub device: ID3D11Device,
    /// Codec implementation to instantiate.
    pub codec: VideoCodec,
    /// Encoded width in pixels.
    pub width: u32,
    /// Encoded height in pixels.
    pub height: u32,
    /// Target frame rate.
    pub fps: u8,
    /// Target bitrate in bits per second.
    pub bitrate: u32,
    /// Maximum bitrate in bits per second.
    pub max_bitrate: u32,
    /// Minimum bitrate in bits per second.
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

        if matches!(self.codec.ty(), VideoCodecType::Decoder(_)) {
            return Err(VideoEncoderError::InvalidCodec);
        }

        if self.fps == 0 {
            return Err(VideoEncoderError::InvalidFrameRate);
        }

        if self.bitrate == 0 || self.min_bitrate == 0 || self.max_bitrate < self.min_bitrate {
            return Err(VideoEncoderError::InvalidBitrate);
        }

        Ok(())
    }
}

/// Stateful FFmpeg video encoder.
///
/// One instance owns one codec context and encodes one stream. NVIDIA and QSV
/// encoders accept only [`VideoFramePayload::D3D11Texture`]. Software encoders
/// accept only [`VideoFramePayload::Software`].
pub struct VideoEncoder {
    source_device: *mut AVBufferRef,
    source_frames: *mut AVBufferRef,
    mapped_device: *mut AVBufferRef,
    mapped_frames: *mut AVBufferRef,
    context: *mut AVCodecContext,
    packet: *mut AVPacket,
    options: VideoEncoderOptions,
}

impl VideoEncoder {
    /// Creates an encoder and initializes the contexts required by its backend.
    ///
    /// Hardware codecs initialize D3D11 and, for QSV, derived QSV hardware
    /// frames. Software codecs consume YUV420P frames directly.
    ///
    /// ```no_run
    /// use nictus_codec::{
    ///     VideoCodec,
    ///     VideoCodecId,
    ///     VideoCodecType,
    ///     VideoEncoder,
    ///     VideoEncoderOptions,
    /// };
    /// use windows::Win32::Graphics::Direct3D11::ID3D11Device;
    ///
    /// fn create(device: ID3D11Device) -> Result<VideoEncoder, Box<dyn std::error::Error>> {
    ///     let encoder = VideoEncoder::new(VideoEncoderOptions {
    ///         device,
    ///         codec: VideoCodec::Nvidia(
    ///             VideoCodecType::Encoder(VideoCodecId::H264),
    ///         ),
    ///         width: 1920,
    ///         height: 1080,
    ///         fps: 60,
    ///         bitrate: 12_000_000,
    ///         max_bitrate: 15_000_000,
    ///         min_bitrate: 6_000_000,
    ///     })?;
    ///
    ///     Ok(encoder)
    /// }
    /// ```
    pub fn new(options: VideoEncoderOptions) -> Result<Self, VideoEncoderError> {
        options.validate()?;

        let codec = unsafe {
            avcodec_find_encoder_by_name(CString::new(options.codec.codec_name()).unwrap().as_ptr())
        };

        if codec.is_null() {
            return Err(VideoEncoderError::CodecNotFound);
        }

        let mut this = Self {
            source_device: null_mut(),
            source_frames: null_mut(),
            mapped_device: null_mut(),
            mapped_frames: null_mut(),
            context: null_mut(),
            packet: null_mut(),
            options,
        };

        if !matches!(this.options.codec, VideoCodec::Fallback(_)) {
            this.source_device = unsafe { av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA) };
            if this.source_device.is_null() {
                return Err(VideoEncoderError::CreateHardwareDevice);
            }

            {
                let device = ManuallyDrop::new(this.options.device.clone());
                let context = unsafe {
                    &mut *((&mut *((&mut *this.source_device).data as *mut AVHWDeviceContext)).hwctx
                        as *mut AVD3D11VADeviceContext)
                };

                context.device = device.as_raw() as *mut FFID3D11Device;
                context.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;

                if unsafe { av_hwdevice_ctx_init(this.source_device) < 0 } {
                    return Err(VideoEncoderError::InitHardwareDevice);
                }
            }

            this.source_frames = unsafe { av_hwframe_ctx_alloc(this.source_device) };
            if this.source_frames.is_null() {
                return Err(VideoEncoderError::CreateHardwareFrames);
            }

            {
                let frames =
                    unsafe { &mut *((&mut *this.source_frames).data as *mut AVHWFramesContext) };

                frames.format = AV_PIX_FMT_D3D11;
                frames.sw_format = AV_PIX_FMT_NV12;
                frames.width = this.options.width as i32;
                frames.height = this.options.height as i32;
                frames.initial_pool_size = 0;

                if unsafe { av_hwframe_ctx_init(this.source_frames) < 0 } {
                    return Err(VideoEncoderError::InitHardwareFrames);
                }
            }

            if matches!(this.options.codec, VideoCodec::Qsv(_)) {
                if unsafe {
                    av_hwdevice_ctx_create_derived(
                        &mut this.mapped_device,
                        AV_HWDEVICE_TYPE_QSV,
                        this.source_device,
                        0,
                    )
                } < 0
                {
                    return Err(VideoEncoderError::CreateQsvDevice);
                }

                if unsafe {
                    av_hwframe_ctx_create_derived(
                        &mut this.mapped_frames,
                        AV_PIX_FMT_QSV,
                        this.mapped_device,
                        this.source_frames,
                        AV_HWFRAME_MAP_READ as i32,
                    )
                } < 0
                {
                    return Err(VideoEncoderError::CreateQsvFrames);
                }
            }
        }

        this.context = unsafe { avcodec_alloc_context3(codec) };
        if this.context.is_null() {
            return Err(VideoEncoderError::CreateContext);
        }

        {
            let context = unsafe { &mut *this.context };

            context.max_b_frames = 0;
            context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            context.width = this.options.width as i32;
            context.height = this.options.height as i32;
            context.time_base = unsafe { av_make_q(1, 90_000) };
            context.framerate = unsafe { av_make_q(this.options.fps as i32, 1) };
            context.bit_rate = i64::from(this.options.bitrate);
            context.rc_max_rate = i64::from(this.options.max_bitrate);
            context.rc_min_rate = i64::from(this.options.min_bitrate);
            context.gop_size = i32::from(this.options.fps) * 2;
            context.rc_buffer_size = (this.options.bitrate / 2).min(i32::MAX as u32) as i32;

            if !matches!(this.options.codec, VideoCodec::Fallback(_)) {
                context.thread_count = 1;
                context.pix_fmt = match this.options.codec {
                    VideoCodec::Qsv(_) => AV_PIX_FMT_QSV,
                    _ => AV_PIX_FMT_D3D11,
                };

                context.hw_device_ctx = unsafe {
                    av_buffer_ref(match this.options.codec {
                        VideoCodec::Qsv(_) => this.mapped_device,
                        _ => this.source_device,
                    })
                };

                context.hw_frames_ctx = unsafe {
                    av_buffer_ref(match this.options.codec {
                        VideoCodec::Qsv(_) => this.mapped_frames,
                        _ => this.source_frames,
                    })
                };

                if context.hw_device_ctx.is_null() || context.hw_frames_ctx.is_null() {
                    return Err(VideoEncoderError::ReferenceHardwareFrames);
                }
            } else {
                context.pix_fmt = AV_PIX_FMT_YUV420P;
                context.thread_count = 0;
            }

            if unsafe { &*codec }.id == AV_CODEC_ID_H264 {
                context.profile = AV_PROFILE_H264_HIGH;
            }
        }

        let mut codec_options = AVOptions::new();
        for (key, value) in this.options.codec.codec_options() {
            codec_options.insert(key, value);
        }

        if unsafe { avcodec_open2(this.context, codec, codec_options.as_mut_raw()) } < 0 {
            return Err(VideoEncoderError::OpenCodec);
        }

        this.packet = unsafe { av_packet_alloc() };
        if this.packet.is_null() {
            return Err(VideoEncoderError::CreatePacket);
        }

        Ok(this)
    }

    /// Submits one video frame to the encoder.
    ///
    /// When this method returns [`Poll::Ready`], FFmpeg has accepted the frame.
    /// [`Poll::Pending`] means the encoder requires encoded output to be
    /// drained before it can accept more input. The provided frame is consumed
    /// in either case.
    ///
    /// Hardware and software frame payloads are intentionally not
    /// interchangeable. A mismatch returns
    /// [`VideoEncoderError::FrameKindMismatch`].
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use std::task::Poll;
    /// use nictus_codec::{VideoEncoder, VideoFrame, VideoFramePayload, VideoFrameType};
    /// use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
    ///
    /// fn submit(
    ///     encoder: &mut VideoEncoder,
    ///     texture: Arc<ID3D11Texture2D>,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let _accepted = encoder.encode(VideoFrame {
    ///         ty: VideoFrameType::KeyFrame,
    ///         width: 1920,
    ///         height: 1080,
    ///         timestamp_us: 0,
    ///         payload: VideoFramePayload::D3D11Texture {
    ///             texture,
    ///             array_index: 0,
    ///         },
    ///     })?;
    ///
    ///     loop {
    ///         match encoder.next_packet()? {
    ///             Poll::Ready(packet) => {
    ///                 let _ = packet.bytes();
    ///             }
    ///             Poll::Pending => break,
    ///         }
    ///     }
    ///
    ///     Ok(())
    /// }
    /// ```
    ///
    /// A software fallback receives YUV420P/I420 planes in Y, U, V order with
    /// explicit row strides:
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use nictus_codec::{VideoEncoder, VideoFrame, VideoFramePayload, VideoFrameType};
    ///
    /// fn submit_yuv420p(
    ///     encoder: &mut VideoEncoder,
    ///     yuv420p: Arc<[u8]>,
    ///     strides: [u32; 3],
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let _accepted = encoder.encode(VideoFrame {
    ///         ty: VideoFrameType::Delta,
    ///         width: 1920,
    ///         height: 1080,
    ///         timestamp_us: 16_667,
    ///         payload: VideoFramePayload::Software {
    ///             data: yuv420p,
    ///             strides,
    ///         },
    ///     })?;
    ///
    ///     Ok(())
    /// }
    /// ```
    pub fn encode(&mut self, source: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        if source.width != self.options.width || source.height != self.options.height {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        // Create the frame shared by every backend and populate common metadata.
        let Some(mut source_frame) = TypedAVFrame::new() else {
            return Err(VideoEncoderError::CreateFrame);
        };

        {
            let source_frame_mut = source_frame.frame_mut();

            source_frame_mut.width = source.width as i32;
            source_frame_mut.height = source.height as i32;
            source_frame_mut.pts =
                (u128::from(source.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;

            source_frame_mut.pict_type = if source.ty == VideoFrameType::KeyFrame {
                AV_PICTURE_TYPE_I
            } else {
                AV_PICTURE_TYPE_NONE
            };

            source_frame_mut.flags = if source.ty == VideoFrameType::KeyFrame {
                AV_FRAME_FLAG_KEY
            } else {
                0
            };
        }

        // Materialize the backend-specific input frame.
        let encode_frame = match self.options.codec {
            VideoCodec::Fallback(_) => {
                let (source_data, source_linesize) = source
                    .payload
                    .software_planes(source.width, source.height)
                    .ok_or(VideoEncoderError::InvalidSoftwareFrame)?;

                // Allocate FFmpeg-owned planes and copy only the visible rows.
                {
                    let frame = source_frame.frame_mut();

                    frame.format = AV_PIX_FMT_YUV420P as i32;
                    if unsafe { av_frame_get_buffer(frame, 32) } < 0 {
                        return Err(VideoEncoderError::CreateFrame);
                    }

                    unsafe {
                        av_image_copy(
                            frame.data.as_mut_ptr(),
                            frame.linesize.as_ptr(),
                            source_data.as_ptr(),
                            source_linesize.as_ptr(),
                            AV_PIX_FMT_YUV420P,
                            source.width as i32,
                            source.height as i32,
                        );
                    }
                }

                source_frame
            }
            _ => {
                let VideoFramePayload::D3D11Texture {
                    texture,
                    array_index,
                } = &source.payload
                else {
                    return Err(VideoEncoderError::FrameKindMismatch);
                };

                // Validate the texture format, dimensions, and owning device.
                {
                    let mut desc = D3D11_TEXTURE2D_DESC::default();

                    unsafe {
                        texture.GetDesc(&mut desc);
                    }

                    if desc.Format != DXGI_FORMAT_NV12 {
                        return Err(VideoEncoderError::UnsupportedTextureFormat);
                    }

                    if desc.Width != source.width || desc.Height != source.height {
                        return Err(VideoEncoderError::TextureSizeMismatch);
                    }

                    if unsafe { texture.GetDevice() }
                        .map_err(|_| VideoEncoderError::TextureDeviceMismatch)?
                        .as_raw()
                        != self.options.device.as_raw()
                    {
                        return Err(VideoEncoderError::TextureDeviceMismatch);
                    }
                }

                // Wrap the texture and retain its Arc until FFmpeg releases the frame.
                {
                    let source_frame_mut = source_frame.frame_mut();

                    source_frame_mut.format = AV_PIX_FMT_D3D11 as i32;
                    source_frame_mut.data[0] = texture.as_raw() as *mut u8;
                    source_frame_mut.data[1] = *array_index as usize as *mut u8;
                    source_frame_mut.extended_data = source_frame_mut.data.as_mut_ptr();
                    source_frame_mut.hw_frames_ctx = unsafe { av_buffer_ref(self.source_frames) };
                    if source_frame_mut.hw_frames_ctx.is_null() {
                        return Err(VideoEncoderError::ReferenceHardwareFrames);
                    }

                    let opaque = Box::into_raw(Box::new(Arc::clone(texture))).cast::<c_void>();
                    source_frame_mut.buf[0] = unsafe {
                        av_buffer_create(
                            source_frame_mut.data[0],
                            1,
                            Some(texture_free_callback),
                            opaque,
                            0,
                        )
                    };

                    if source_frame_mut.buf[0].is_null() {
                        unsafe {
                            texture_free_callback(opaque, null_mut());
                        }

                        return Err(VideoEncoderError::CreateFrameBuffer);
                    }
                }

                match self.options.codec {
                    // QSV consumes a mapped hardware frame instead of the source frame.
                    VideoCodec::Qsv(_) => {
                        let Some(mut mapped_frame) = TypedAVFrame::new() else {
                            return Err(VideoEncoderError::CreateFrame);
                        };

                        // Apply the shared frame metadata once after mapping.
                        {
                            let mapped_frame_mut = mapped_frame.frame_mut();
                            let source_frame_ref = source_frame.frame();

                            mapped_frame_mut.format = AV_PIX_FMT_QSV as i32;
                            mapped_frame_mut.width = source_frame_ref.width;
                            mapped_frame_mut.height = source_frame_ref.height;
                            mapped_frame_mut.pict_type = source_frame_ref.pict_type;
                            mapped_frame_mut.flags = source_frame_ref.flags;
                            mapped_frame_mut.pts = source_frame_ref.pts;
                            mapped_frame_mut.hw_frames_ctx =
                                unsafe { av_buffer_ref(self.mapped_frames) };

                            if mapped_frame_mut.hw_frames_ctx.is_null() {
                                return Err(VideoEncoderError::ReferenceHardwareFrames);
                            }
                        }

                        if unsafe {
                            av_hwframe_map(
                                mapped_frame.as_ptr(),
                                source_frame.as_ptr(),
                                AV_HWFRAME_MAP_READ as i32,
                            )
                        } < 0
                        {
                            return Err(VideoEncoderError::MapHardwareFrame);
                        }

                        mapped_frame.frame_mut().extended_data =
                            mapped_frame.frame_mut().data.as_mut_ptr();

                        mapped_frame
                    }
                    VideoCodec::Nvidia(_) => source_frame,
                    _ => unreachable!(),
                }
            }
        };

        // Submission transfers an FFmpeg reference; the local frames may then drop.
        match unsafe { avcodec_send_frame(self.context, encode_frame.as_ptr()) } {
            0 => Ok(Poll::Ready(())),
            EAGAIN => Ok(Poll::Pending),
            _ => Err(VideoEncoderError::SendFrame),
        }
    }

    /// Polls the next encoded packet.
    ///
    /// The returned packet borrows the encoder mutably. Drain it before the
    /// next call to [`Self::encode`].
    ///
    /// ```no_run
    /// use std::task::Poll;
    /// use nictus_codec::VideoEncoder;
    ///
    /// fn drain(encoder: &mut VideoEncoder) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    ///     let mut encoded = Vec::new();
    ///
    ///     loop {
    ///         match encoder.next_packet()? {
    ///             Poll::Ready(packet) => {
    ///                 encoded.extend_from_slice(packet.bytes());
    ///             }
    ///             Poll::Pending => break,
    ///         }
    ///     }
    ///
    ///     Ok(encoded)
    /// }
    /// ```
    pub fn next_packet(&mut self) -> Result<Poll<PacketRef<'_>>, VideoEncoderError> {
        match unsafe { avcodec_receive_packet(self.context, self.packet) } {
            0 => Ok(Poll::Ready(PacketRef::from_raw(self.packet))),
            EAGAIN => Ok(Poll::Pending),
            _ => Err(VideoEncoderError::ReadPacket),
        }
    }

    /// Signals end-of-input so the encoder can emit delayed packets.
    ///
    /// Call [`Self::next_packet`] repeatedly after this method. `Ok(())`
    /// indicates that the encoder accepted the request or is already in a
    /// state where it can be drained.
    ///
    /// ```no_run
    /// use std::task::Poll;
    /// use nictus_codec::VideoEncoder;
    ///
    /// fn finish(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    ///     encoder.flush()?;
    ///
    ///     loop {
    ///         match encoder.next_packet()? {
    ///             Poll::Ready(packet) => {
    ///                 let _ = packet.bytes();
    ///             }
    ///             Poll::Pending => break,
    ///         }
    ///     }
    ///
    ///     Ok(())
    /// }
    /// ```
    pub fn flush(&mut self) -> Result<(), VideoEncoderError> {
        match unsafe { avcodec_send_frame(self.context, null_mut()) } {
            0 | EAGAIN | AVERROR_EOF => Ok(()),
            _ => Err(VideoEncoderError::Flush),
        }
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        if !self.packet.is_null() {
            unsafe {
                av_packet_free(&mut self.packet);
            }
        }

        if !self.context.is_null() {
            unsafe {
                avcodec_free_context(&mut self.context);
            }
        }

        if !self.mapped_frames.is_null() {
            unsafe {
                av_buffer_unref(&mut self.mapped_frames);
            }
        }

        if !self.mapped_device.is_null() {
            unsafe {
                av_buffer_unref(&mut self.mapped_device);
            }
        }

        if !self.source_frames.is_null() {
            unsafe {
                av_buffer_unref(&mut self.source_frames);
            }
        }

        if !self.source_device.is_null() {
            unsafe {
                av_buffer_unref(&mut self.source_device);
            }
        }
    }
}

unsafe extern "C" fn texture_free_callback(opaque: *mut c_void, _data: *mut u8) {
    if !opaque.is_null() {
        unsafe {
            drop(Box::from_raw(opaque.cast::<Arc<ID3D11Texture2D>>()));
        }
    }
}

impl VideoFramePayload {
    fn software_planes(&self, width: u32, height: u32) -> Option<([*const u8; 3], [i32; 3])> {
        let Self::Software { data, strides } = self else {
            return None;
        };

        let chroma_width = width / 2;
        let chroma_height = height as usize / 2;
        if strides[0] < width
            || strides[1] < chroma_width
            || strides[2] < chroma_width
            || strides.iter().any(|stride| *stride > i32::MAX as u32)
        {
            return None;
        }

        let y_len = strides[0] as usize * height as usize;
        let v_offset = y_len + strides[1] as usize * chroma_height;
        if data.len() < v_offset + strides[2] as usize * chroma_height {
            return None;
        }

        Some((
            [data.as_ptr(), unsafe { data.as_ptr().add(y_len) }, unsafe {
                data.as_ptr().add(v_offset)
            }],
            strides.map(|stride| stride as i32),
        ))
    }
}
