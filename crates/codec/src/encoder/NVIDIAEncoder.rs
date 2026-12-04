//! NVIDIA NVENC backend using the shared D3D11 device.

use std::{ptr::null_mut, sync::Arc, task::Poll};

use ffmpeg_sys_next::{
    AV_CODEC_FLAG_LOW_DELAY, AV_FRAME_FLAG_KEY, AV_PROFILE_H264_HIGH, AV_PROFILE_HEVC_MAIN,
    AVBufferRef, AVCodec, AVCodecContext,
    AVCodecID::{AV_CODEC_ID_H264, AV_CODEC_ID_HEVC},
    AVD3D11VADeviceContext, AVERROR, AVERROR_EOF, AVFrame, AVHWDeviceContext,
    AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA,
    AVHWFramesContext, AVPacket,
    AVPictureType::{AV_PICTURE_TYPE_I, AV_PICTURE_TYPE_NONE},
    AVPixelFormat::{AV_PIX_FMT_D3D11, AV_PIX_FMT_NV12},
    EAGAIN, av_buffer_create, av_buffer_ref, av_buffer_unref, av_frame_alloc, av_frame_free,
    av_frame_unref, av_hwdevice_ctx_alloc, av_hwdevice_ctx_init, av_hwframe_ctx_alloc,
    av_hwframe_ctx_init, av_make_q, av_packet_alloc, av_packet_free, avcodec_alloc_context3,
    avcodec_free_context, avcodec_open2, avcodec_receive_packet, avcodec_send_frame,
};

use hal::{
    Graphics, TextureFormat,
    windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE},
};

use crate::{
    AVOptions, PacketRef, VideoEncoderError, VideoEncoderOptions, VideoFrame, VideoFramePayload,
    VideoFrameType,
    encoder::{D3D11FrameDescriptor, texture_owner_free},
};

/// NVENC encoder state for one stream.
///
/// The encoder retains the shared HAL graphics device and owns the FFmpeg
/// hardware-device/frame contexts. NV12 textures are passed to FFmpeg through
/// the common [`D3D11FrameDescriptor`] ownership payload, so the Rust texture
/// remains alive until FFmpeg releases its `AVBufferRef`.
pub struct Encoder {
    graphics: Arc<Graphics>,
    context: *mut AVCodecContext,
    device: *mut AVBufferRef,
    frames: *mut AVBufferRef,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
}

// The backend is moved between worker threads, never shared concurrently.
// Raw FFmpeg and D3D11 pointers are owned by this value; the public facade
// requires exclusive access for every operation.
unsafe impl Send for Encoder {}

impl Encoder {
    /// Creates an NVENC stream around the shared HAL graphics device.
    ///
    /// This constructor performs the hardware-context setup and must only be
    /// called after the public encoder options have been validated.
    pub fn new(
        codec: *const AVCodec,
        graphics: Arc<Graphics>,
        options: &VideoEncoderOptions,
    ) -> Result<Self, VideoEncoderError> {
        let mut this = Self {
            context: null_mut(),
            device: null_mut(),
            frames: null_mut(),
            packet: null_mut(),
            frame: null_mut(),
            graphics,
        };

        this.device = unsafe { av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA) };
        if this.device.is_null() {
            return Err(VideoEncoderError::CreateHardwareDevice);
        }

        let device = unsafe {
            &mut *((&mut *((&mut *this.device).data as *mut AVHWDeviceContext)).hwctx
                as *mut AVD3D11VADeviceContext)
        };

        device.device = this.graphics.retain_device_handle() as *mut _;
        device.device_context = this.graphics.retain_context_handle() as *mut _;
        device.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;

        if unsafe { av_hwdevice_ctx_init(this.device) } < 0 {
            return Err(VideoEncoderError::InitHardwareDevice);
        }

        this.frames = unsafe { av_hwframe_ctx_alloc(this.device) };
        if this.frames.is_null() {
            return Err(VideoEncoderError::CreateHardwareFrames);
        }

        let frames = unsafe { &mut *((&mut *this.frames).data as *mut AVHWFramesContext) };

        frames.format = AV_PIX_FMT_D3D11;
        frames.sw_format = AV_PIX_FMT_NV12;
        frames.width = options.width as i32;
        frames.height = options.height as i32;
        frames.initial_pool_size = 0;

        if unsafe { av_hwframe_ctx_init(this.frames) } < 0 {
            return Err(VideoEncoderError::InitHardwareFrames);
        }

        this.context = unsafe { avcodec_alloc_context3(codec) };
        if this.context.is_null() {
            return Err(VideoEncoderError::CreateContext);
        }

        let context = unsafe { &mut *this.context };

        context.max_b_frames = 0;
        context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
        context.width = options.width as i32;
        context.height = options.height as i32;
        context.time_base = unsafe { av_make_q(1, 90_000) };
        context.framerate = unsafe { av_make_q(options.fps as i32, 1) };
        context.bit_rate = i64::from(options.bitrate);
        context.rc_max_rate = i64::from(options.max_bitrate);
        context.rc_min_rate = i64::from(options.min_bitrate);
        context.gop_size = i32::from(options.fps) * 2;
        context.rc_buffer_size = (options.bitrate / 8).min(i32::MAX as u32) as i32;
        context.thread_count = 1;
        context.pix_fmt = AV_PIX_FMT_D3D11;
        context.hw_frames_ctx = unsafe { av_buffer_ref(this.frames) };

        if context.hw_frames_ctx.is_null() {
            return Err(VideoEncoderError::ReferenceHardwareFrames);
        }

        match unsafe { &*codec }.id {
            AV_CODEC_ID_H264 => context.profile = AV_PROFILE_H264_HIGH,
            AV_CODEC_ID_HEVC => context.profile = AV_PROFILE_HEVC_MAIN,
            _ => {}
        }

        let mut av_options = AVOptions::new();
        for (key, value) in options.codec.encoder_options() {
            av_options.insert(key, value);
        }

        if unsafe { avcodec_open2(this.context, codec, av_options.as_mut_raw()) } < 0 {
            return Err(VideoEncoderError::OpenCodec);
        }

        this.packet = unsafe { av_packet_alloc() };
        if this.packet.is_null() {
            return Err(VideoEncoderError::CreatePacket);
        }

        this.frame = unsafe { av_frame_alloc() };
        if this.frame.is_null() {
            return Err(VideoEncoderError::CreateFrame);
        }

        Ok(this)
    }

    /// Submits one NV12 D3D11 texture to NVENC.
    ///
    /// The input texture is validated against the encoder's Graphics device
    /// and configured dimensions. The frame is always cleared after the
    /// operation, including error paths, so a failed submission cannot pin a
    /// texture owner indefinitely.
    pub fn encode(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        let result = self.send_frame(input);

        unsafe {
            av_frame_unref(self.frame);
        }

        result
    }

    fn send_frame(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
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

        if texture.texture_format() != TextureFormat::NV12 {
            return Err(VideoEncoderError::UnsupportedTextureFormat);
        }

        let context = unsafe { &*self.context };

        if texture.width() != context.width as u32 || texture.height() != context.height as u32 {
            return Err(VideoEncoderError::TextureSizeMismatch);
        }

        let frame = unsafe { &mut *self.frame };

        frame.width = input.width as i32;
        frame.height = input.height as i32;
        frame.format = AV_PIX_FMT_D3D11 as i32;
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

        let raw_texture = texture.raw_handle();
        let descriptor = Box::into_raw(Box::new(D3D11FrameDescriptor {
            texture: raw_texture,
            index: array_index as isize,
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

        frame.buf[0] = buffer;
        frame.data[0] = raw_texture.cast();
        frame.data[1] = array_index as usize as *mut u8;
        frame.extended_data = frame.data.as_mut_ptr();
        frame.hw_frames_ctx = unsafe { av_buffer_ref(self.frames) };

        if frame.hw_frames_ctx.is_null() {
            return Err(VideoEncoderError::ReferenceHardwareFrames);
        }

        match unsafe { avcodec_send_frame(self.context, self.frame) } {
            0 => Ok(Poll::Ready(())),
            error if error == AVERROR(EAGAIN) => Ok(Poll::Pending),
            _ => Err(VideoEncoderError::SendFrame),
        }
    }

    /// Polls one encoded packet from NVENC.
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

    /// Updates rate-control fields on the existing NVENC context.
    pub fn set_rates(
        &mut self,
        bitrate: u32,
        max_bitrate: u32,
        fps: u32,
    ) -> Result<(), VideoEncoderError> {
        let context = unsafe { &mut *self.context };

        context.bit_rate = i64::from(bitrate);
        context.rc_max_rate = i64::from(max_bitrate);
        context.rc_buffer_size = (bitrate / 8).min(i32::MAX as u32) as i32;
        context.framerate = unsafe { av_make_q(fps as i32, 1) };
        context.gop_size = fps as i32 * 2;

        Ok(())
    }

    /// Signals end-of-input to NVENC.
    pub fn flush(&mut self) -> Result<(), VideoEncoderError> {
        match unsafe { avcodec_send_frame(self.context, null_mut()) } {
            0 | AVERROR_EOF => Ok(()),
            error if error == AVERROR(EAGAIN) => Ok(()),
            _ => Err(VideoEncoderError::Flush),
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if !self.context.is_null() {
            unsafe {
                avcodec_free_context(&mut self.context);
            }
        }

        if !self.frame.is_null() {
            unsafe {
                av_frame_free(&mut self.frame);
            }
        }

        for context in [&mut self.frames, &mut self.device] {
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
