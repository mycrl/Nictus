//! FFmpeg-backed video encoder.

use std::{
    ffi::{CString, c_void},
    ptr::null_mut,
    sync::Arc,
    task::Poll,
};

use convert::{SoftwareConverter, SoftwareConverterError};
use ffmpeg_sys_next::{
    AV_CODEC_FLAG_LOW_DELAY, AV_FRAME_FLAG_KEY, AV_HWFRAME_MAP_READ, AV_PROFILE_H264_HIGH,
    AVBufferRef, AVCodecContext,
    AVCodecID::AV_CODEC_ID_H264,
    AVD3D11VADeviceContext, AVERROR, AVERROR_EOF, AVHWDeviceContext,
    AVHWDeviceType::{AV_HWDEVICE_TYPE_D3D11VA, AV_HWDEVICE_TYPE_QSV},
    AVHWFramesContext, AVPacket,
    AVPictureType::{AV_PICTURE_TYPE_I, AV_PICTURE_TYPE_NONE},
    AVPixelFormat::{AV_PIX_FMT_D3D11, AV_PIX_FMT_NV12, AV_PIX_FMT_QSV, AV_PIX_FMT_YUV420P},
    EAGAIN, av_buffer_create, av_buffer_ref, av_buffer_unref, av_frame_get_buffer,
    av_hwdevice_ctx_alloc, av_hwdevice_ctx_create_derived, av_hwdevice_ctx_init,
    av_hwframe_ctx_alloc, av_hwframe_ctx_create_derived, av_hwframe_ctx_init,
    av_hwframe_get_buffer, av_hwframe_map, av_image_copy, av_make_q, av_packet_alloc,
    av_packet_free, avcodec_alloc_context3, avcodec_find_encoder_by_name, avcodec_free_context,
    avcodec_open2, avcodec_receive_packet, avcodec_send_frame,
};

use hal::{
    Graphics, Texture, TextureFormat,
    windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE},
};

use thiserror::Error;

use crate::{
    AVOptions, PacketRef, TypedAVFrame, VideoCodec, VideoFrame, VideoFramePayload, VideoFrameType,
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
    #[error("bitrates must be non-zero and max_bitrate must be at least min_bitrate")]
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
/// Bitrates are expressed in bits per second.
#[derive(Debug, Clone)]
pub struct VideoEncoderOptions {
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

        if self.fps == 0 {
            return Err(VideoEncoderError::InvalidFrameRate);
        }

        if self.bitrate == 0 || self.min_bitrate == 0 || self.max_bitrate < self.min_bitrate {
            return Err(VideoEncoderError::InvalidBitrate);
        }

        Ok(())
    }
}

// This descriptor is the ownership payload for an FFmpeg AVBufferRef. FFmpeg
// treats the texture as opaque data; keeping the Arc here guarantees that the
// D3D11 texture outlives every encoder reference to the frame.
#[repr(C)]
struct D3D11FrameDescriptor {
    texture: *mut c_void,
    index: usize,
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

/// Stateful FFmpeg video encoder.
///
/// One instance owns one codec context and encodes one stream. Hardware
/// encoders accept D3D11 textures. Software encoders accept I420 directly or
/// convert D3D11 textures through the HAL buffer path.
pub struct VideoEncoder {
    // FFmpeg codec state and the hardware resources attached to it. Every
    // pointer is nullable only while `new` is still building the instance or
    // after a failed initialization starts unwinding.
    context: *mut AVCodecContext,
    hardware_device: *mut AVBufferRef,
    hardware_frames: *mut AVBufferRef,
    derived_device: *mut AVBufferRef,
    derived_frames: *mut AVBufferRef,
    graphics: Arc<Graphics>,
    packet: *mut AVPacket,
    options: VideoEncoderOptions,
    software_converter: Option<SoftwareConverter>,
    frame: TypedAVFrame,
    derived_frame: Option<TypedAVFrame>,
}

unsafe impl Send for VideoEncoder {}

impl VideoEncoder {
    /// Creates an encoder and initializes the contexts required by its backend.
    ///
    /// The shared `graphics` instance is required for every implementation. It
    /// is retained by the encoder even when a software codec does not attach it
    /// to the FFmpeg context.
    pub fn new(
        options: VideoEncoderOptions,
        graphics: Arc<Graphics>,
    ) -> Result<Self, VideoEncoderError> {
        options.validate()?;
        let name = CString::new(options.codec.codec_name()).expect("codec names contain no nul");
        let codec = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        if codec.is_null() {
            return Err(VideoEncoderError::CodecNotFound);
        }

        // Construct the complete owner before allocating any native resource.
        // Every `?` below therefore unwinds through Drop and releases whatever
        // has been initialized so far, instead of duplicating cleanup branches.
        let mut this = Self {
            context: null_mut(),
            hardware_device: null_mut(),
            hardware_frames: null_mut(),
            derived_device: null_mut(),
            derived_frames: null_mut(),
            graphics,
            packet: null_mut(),
            options,
            software_converter: None,
            frame: TypedAVFrame::new().ok_or(VideoEncoderError::CreateFrame)?,
            derived_frame: None,
        };

        if !matches!(this.options.codec, VideoCodec::Fallback(_)) {
            // Hardware encoders borrow the process-wide Graphics instance.
            // The FFmpeg device context keeps its own COM reference through
            // retain_device_handle.
            this.hardware_device = unsafe { av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA) };
            if this.hardware_device.is_null() {
                return Err(VideoEncoderError::CreateHardwareDevice);
            }

            {
                let raw_device = this.graphics.retain_device_handle();
                let device = unsafe {
                    &mut *((&mut *((&mut *this.hardware_device).data as *mut AVHWDeviceContext))
                        .hwctx as *mut AVD3D11VADeviceContext)
                };

                device.device = raw_device as *mut _;
                device.device_context = this.graphics.retain_context_handle() as *mut _;
                device.BindFlags =
                    (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            }

            if unsafe { av_hwdevice_ctx_init(this.hardware_device) } < 0 {
                return Err(VideoEncoderError::InitHardwareDevice);
            }

            this.hardware_frames = unsafe { av_hwframe_ctx_alloc(this.hardware_device) };
            if this.hardware_frames.is_null() {
                return Err(VideoEncoderError::CreateHardwareFrames);
            }

            {
                let frames =
                    unsafe { &mut *((&mut *this.hardware_frames).data as *mut AVHWFramesContext) };

                frames.format = AV_PIX_FMT_D3D11;
                frames.sw_format = AV_PIX_FMT_NV12;
                frames.width = this.options.width as i32;
                frames.height = this.options.height as i32;
                frames.initial_pool_size = 0;
            }

            if unsafe { av_hwframe_ctx_init(this.hardware_frames) } < 0 {
                return Err(VideoEncoderError::InitHardwareFrames);
            }

            if matches!(this.options.codec, VideoCodec::Qsv(_)) {
                this.derived_frame =
                    Some(TypedAVFrame::new().ok_or(VideoEncoderError::CreateFrame)?);

                // QSV requires a device derived from the same D3D11 device and
                // a QSV frame context derived from the D3D11 NV12 frame pool.
                if unsafe {
                    av_hwdevice_ctx_create_derived(
                        &mut this.derived_device,
                        AV_HWDEVICE_TYPE_QSV,
                        this.hardware_device,
                        0,
                    )
                } < 0
                {
                    return Err(VideoEncoderError::CreateQsvDevice);
                }

                if unsafe {
                    av_hwframe_ctx_create_derived(
                        &mut this.derived_frames,
                        AV_PIX_FMT_QSV,
                        this.derived_device,
                        this.hardware_frames,
                        AV_HWFRAME_MAP_READ as i32,
                    )
                } < 0
                {
                    return Err(VideoEncoderError::CreateQsvFrames);
                }
            }
        } else {
            // The converter is only needed when a fallback encoder receives a
            // D3D11 texture and has to produce software I420 into an AVFrame.
            this.software_converter = Some(
                SoftwareConverter::new(this.options.width, this.options.height).map_err(
                    |error| match error {
                        SoftwareConverterError::Frame => VideoEncoderError::CreateFrame,
                        SoftwareConverterError::Create | SoftwareConverterError::Convert => {
                            VideoEncoderError::CreateSoftwareConverter
                        }
                    },
                )?,
            );
        }

        this.context = unsafe { avcodec_alloc_context3(codec) };
        if this.context.is_null() {
            return Err(VideoEncoderError::CreateContext);
        }

        {
            // Hardware encoders receive a D3D11 or derived QSV frame context.
            // hw_frames_ctx is mandatory for hardware pixel formats and carries
            // the matching device reference; hw_device_ctx is unnecessary here.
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
            context.rc_buffer_size = (this.options.bitrate / 8).min(i32::MAX as u32) as i32;

            if !this.hardware_device.is_null() {
                context.thread_count = 1;
                context.pix_fmt = match this.options.codec {
                    VideoCodec::Qsv(_) => AV_PIX_FMT_QSV,
                    _ => AV_PIX_FMT_D3D11,
                };

                // Retain one independent reference for avcodec_open2 to consume.
                // The original context remains owned by the matching hardware
                // field and is still available for wrapping subsequent inputs.
                context.hw_frames_ctx = unsafe {
                    av_buffer_ref(match this.options.codec {
                        VideoCodec::Qsv(_) => this.derived_frames,
                        _ => this.hardware_frames,
                    })
                };

                if context.hw_frames_ctx.is_null() {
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
        for (key, value) in this.options.codec.encoder_options() {
            codec_options.insert(key, value);
        }

        if unsafe { avcodec_open2(this.context, codec, codec_options.as_mut_raw()) } < 0 {
            return Err(VideoEncoderError::OpenCodec);
        }

        // The packet is reused for every encoded output. It is independent of
        // the hardware frame contexts and is freed last during teardown.
        this.packet = unsafe { av_packet_alloc() };
        if this.packet.is_null() {
            return Err(VideoEncoderError::CreatePacket);
        }

        Ok(this)
    }

    /// Submits one video frame to the encoder.
    pub fn encode(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        if input.width == 0 || input.height == 0 {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        if input.width != self.options.width || input.height != self.options.height {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        {
            self.frame.clear();

            if let Some(derived_frame) = &mut self.derived_frame {
                derived_frame.clear();
            }
        }

        {
            let frame = self.frame.as_mut();

            frame.width = input.width as i32;
            frame.height = input.height as i32;
            frame.pts = (u128::from(input.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;
            frame.pict_type = if input.ty == VideoFrameType::Key {
                AV_PICTURE_TYPE_I
            } else {
                AV_PICTURE_TYPE_NONE
            };

            frame.flags = if input.ty == VideoFrameType::Key {
                AV_FRAME_FLAG_KEY
            } else {
                0
            };
        }

        let result = {
            let encode_frame = match self.options.codec {
                VideoCodec::Fallback(_) => {
                    match &input.payload {
                        VideoFramePayload::Software { data, strides } => {
                            let chroma_width = input.width / 2;
                            let chroma_height = input.height as usize / 2;
                            if strides[0] < input.width
                                || strides[1] < chroma_width
                                || strides[2] < chroma_width
                                || strides.iter().any(|stride| *stride > i32::MAX as u32)
                            {
                                return Err(VideoEncoderError::InvalidSoftwareFrame);
                            }

                            let y_len = strides[0] as usize * input.height as usize;
                            let v_offset = y_len + strides[1] as usize * chroma_height;
                            if data.len() < v_offset + strides[2] as usize * chroma_height {
                                return Err(VideoEncoderError::InvalidSoftwareFrame);
                            }

                            let frame = self.frame.as_mut();

                            frame.format = AV_PIX_FMT_YUV420P as i32;
                            frame.width = input.width as i32;
                            frame.height = input.height as i32;

                            if unsafe { av_frame_get_buffer(frame, 32) } < 0 {
                                return Err(VideoEncoderError::CreateFrame);
                            }

                            unsafe {
                                av_image_copy(
                                    frame.data.as_mut_ptr(),
                                    frame.linesize.as_ptr(),
                                    [
                                        data.as_ptr(),
                                        data.as_ptr().add(y_len),
                                        data.as_ptr().add(v_offset),
                                    ]
                                    .as_ptr(),
                                    strides.map(|stride| stride as i32).as_ptr(),
                                    AV_PIX_FMT_YUV420P,
                                    input.width as i32,
                                    input.height as i32,
                                );
                            }
                        }
                        VideoFramePayload::D3D11Texture { texture, .. } => {
                            let buffer = texture
                                .to_buffer(self.options.width, self.options.height)
                                .map_err(|_| VideoEncoderError::InvalidSoftwareFrame)?;

                            self.software_converter
                                .as_mut()
                                .ok_or(VideoEncoderError::CreateSoftwareConverter)?
                                .convert(self.frame.as_mut(), &buffer.data, buffer.row_pitch)
                                .map_err(|error| match error {
                                    SoftwareConverterError::Frame => VideoEncoderError::CreateFrame,
                                    SoftwareConverterError::Create
                                    | SoftwareConverterError::Convert => {
                                        VideoEncoderError::ConvertSoftwareFrame
                                    }
                                })?;
                        }
                    };

                    self.frame.as_ptr()
                }
                _ => {
                    // Hardware encoders only accept textures created on the same
                    // Graphics instance. Cross-device sharing is intentionally out
                    // of scope for this path.
                    let VideoFramePayload::D3D11Texture {
                        texture,
                        array_index,
                    } = input.payload
                    else {
                        return Err(VideoEncoderError::FrameKindMismatch);
                    };

                    if !Arc::ptr_eq(&self.graphics, texture.graphics()) {
                        return Err(VideoEncoderError::TextureDeviceMismatch);
                    }

                    match texture.texture_format() {
                        TextureFormat::BGRA | TextureFormat::RGBA => {
                            // Convert directly into a newly allocated D3D11 hardware
                            // frame so the encoder never observes a CPU buffer.
                            if unsafe {
                                av_hwframe_get_buffer(self.hardware_frames, self.frame.as_ptr(), 0)
                            } < 0
                            {
                                return Err(VideoEncoderError::CreateFrameBuffer);
                            }

                            let target = self.frame.as_ref().data[0].cast::<c_void>();
                            if target.is_null() {
                                return Err(VideoEncoderError::CreateFrameBuffer);
                            }

                            unsafe { texture.convert_to_raw(target) }
                                .map_err(|_| VideoEncoderError::TextureConversionFailed)?;
                        }
                        TextureFormat::NV12
                            if texture.width() == self.options.width
                                && texture.height() == self.options.height =>
                        {
                            // Wrap the independent Texture in an AVBufferRef. The
                            // descriptor keeps its Arc alive until FFmpeg releases
                            // every reference to this input frame.
                            let texture_handle = texture.raw_handle();
                            let descriptor = Box::into_raw(Box::new(D3D11FrameDescriptor {
                                texture: texture_handle,
                                index: array_index as usize,
                                owner: texture,
                            }))
                            .cast::<u8>();

                            let buffer = unsafe {
                                av_buffer_create(
                                    descriptor,
                                    std::mem::size_of::<D3D11FrameDescriptor>(),
                                    Some(texture_owner_free),
                                    null_mut(),
                                    0,
                                )
                            };

                            if buffer.is_null() {
                                unsafe {
                                    drop(Box::from_raw(descriptor.cast::<D3D11FrameDescriptor>()));
                                }

                                return Err(VideoEncoderError::CreateFrameBuffer);
                            }

                            {
                                let frame = self.frame.as_mut();

                                frame.format = AV_PIX_FMT_D3D11 as i32;
                                frame.width = self.options.width as i32;
                                frame.height = self.options.height as i32;
                                frame.data[0] = texture_handle.cast();
                                frame.data[1] = array_index as usize as *mut u8;
                                frame.extended_data = frame.data.as_mut_ptr();
                                frame.buf[0] = buffer;
                                frame.hw_frames_ctx =
                                    unsafe { av_buffer_ref(self.hardware_frames) };

                                if frame.hw_frames_ctx.is_null() {
                                    return Err(VideoEncoderError::ReferenceHardwareFrames);
                                }
                            }
                        }
                        TextureFormat::NV12 => {
                            return Err(VideoEncoderError::TextureSizeMismatch);
                        }
                    }

                    match self.options.codec {
                        VideoCodec::Qsv(_) => {
                            let frame = self.frame.as_ref();

                            // QSV consumes a derived hardware frame. The destination
                            // frame retains the QSV frame context independently of
                            // the source D3D11 frame.
                            let derived_frame = self
                                .derived_frame
                                .as_mut()
                                .ok_or(VideoEncoderError::CreateFrame)?
                                .as_mut();

                            {
                                derived_frame.format = AV_PIX_FMT_QSV as i32;
                                derived_frame.width = frame.width;
                                derived_frame.height = frame.height;
                                derived_frame.pict_type = frame.pict_type;
                                derived_frame.flags = frame.flags;
                                derived_frame.pts = frame.pts;
                                derived_frame.hw_frames_ctx =
                                    unsafe { av_buffer_ref(self.derived_frames) };

                                if derived_frame.hw_frames_ctx.is_null() {
                                    return Err(VideoEncoderError::ReferenceHardwareFrames);
                                }
                            }

                            if unsafe {
                                av_hwframe_map(
                                    derived_frame,
                                    self.frame.as_ptr(),
                                    AV_HWFRAME_MAP_READ as i32,
                                )
                            } < 0
                            {
                                return Err(VideoEncoderError::MapHardwareFrame);
                            }

                            derived_frame.extended_data = derived_frame.data.as_mut_ptr();

                            derived_frame
                        }
                        VideoCodec::Nvidia(_) => self.frame.as_ptr(),
                        _ => unreachable!(),
                    }
                }
            };

            match unsafe { avcodec_send_frame(self.context, encode_frame) } {
                0 => Ok(Poll::Ready(())),
                error if error == AVERROR(EAGAIN) => Ok(Poll::Pending),
                _ => Err(VideoEncoderError::SendFrame),
            }
        };

        {
            self.frame.clear();

            if let Some(derived_frame) = &mut self.derived_frame {
                derived_frame.clear();
            }
        }

        result
    }

    /// Polls the next encoded packet.
    pub fn next_packet(&mut self) -> Result<Poll<PacketRef<'_>>, VideoEncoderError> {
        match unsafe { avcodec_receive_packet(self.context, self.packet) } {
            0 => Ok(Poll::Ready(PacketRef::from_raw(self.packet))),
            error if error == AVERROR(EAGAIN) => Ok(Poll::Pending),
            error => {
                tracing::error!(target: "codec", error, "failed to receive FFmpeg packet");

                Err(VideoEncoderError::ReadPacket)
            }
        }
    }

    /// Applies new rate-control targets without rebuilding the encoder.
    pub fn set_rates(
        &mut self,
        bitrate: u32,
        max_bitrate: u32,
        fps: u32,
    ) -> Result<(), VideoEncoderError> {
        if bitrate == 0 || max_bitrate < bitrate {
            return Err(VideoEncoderError::InvalidBitrate);
        }

        if fps == 0 {
            return Err(VideoEncoderError::InvalidFrameRate);
        }

        self.options.bitrate = bitrate;
        self.options.max_bitrate = max_bitrate;
        self.options.fps = fps.min(u8::MAX as u32) as u8;

        let context = unsafe { &mut *self.context };

        context.bit_rate = i64::from(bitrate);
        context.rc_max_rate = i64::from(max_bitrate);
        context.rc_buffer_size = (bitrate / 8).min(i32::MAX as u32) as i32;
        context.framerate = unsafe { av_make_q(fps as i32, 1) };

        Ok(())
    }

    /// Signals end-of-input so the encoder can emit delayed packets.
    pub fn flush(&mut self) -> Result<(), VideoEncoderError> {
        match unsafe { avcodec_send_frame(self.context, null_mut()) } {
            0 | AVERROR_EOF => Ok(()),
            error if error == AVERROR(EAGAIN) => Ok(()),
            _ => Err(VideoEncoderError::Flush),
        }
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        // Freeing the codec context first releases any references it owns to
        // hw_frames_ctx. The underlying hardware buffers are then released by
        // the remaining fields exactly once.

        tracing::debug!(
            target: "codec.lifecycle",
            implementation = self.options.codec.codec_name(),
            options = ?self.options,
            "releasing FFmpeg video encoder resources"
        );

        if !self.context.is_null() {
            unsafe {
                avcodec_free_context(&mut self.context);
            }
        }

        {
            self.frame.clear();

            if let Some(derived_frame) = &mut self.derived_frame {
                derived_frame.clear();
            }
        }

        for context in [
            &mut self.derived_frames,
            &mut self.derived_device,
            &mut self.hardware_frames,
            &mut self.hardware_device,
        ] {
            if !context.is_null() {
                unsafe {
                    av_buffer_unref(context);
                }
            }
        }

        if !self.packet.is_null() {
            unsafe {
                av_packet_free(&mut self.packet);
            }
        }
    }
}
