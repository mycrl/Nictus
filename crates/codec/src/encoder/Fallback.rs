//! CPU-backed FFmpeg encoder used when no usable hardware encoder exists.

use std::{ptr::null_mut, task::Poll};

use convert::{SoftwareConverter, SoftwareConverterError};
use ffmpeg_sys_next::{
    AV_CODEC_FLAG_LOW_DELAY, AV_FRAME_FLAG_KEY, AV_PROFILE_H264_HIGH, AV_PROFILE_HEVC_MAIN,
    AVCodec, AVCodecContext,
    AVCodecID::{AV_CODEC_ID_H264, AV_CODEC_ID_HEVC},
    AVERROR, AVERROR_EOF, AVFrame, AVPacket,
    AVPictureType::{AV_PICTURE_TYPE_I, AV_PICTURE_TYPE_NONE},
    AVPixelFormat::AV_PIX_FMT_YUV420P,
    EAGAIN, av_frame_alloc, av_frame_free, av_frame_get_buffer, av_frame_unref, av_image_copy,
    av_make_q, av_packet_alloc, av_packet_free, avcodec_alloc_context3, avcodec_free_context,
    avcodec_open2, avcodec_receive_packet, avcodec_send_frame,
};

use crate::{
    AVOptions, PacketRef, VideoEncoderError, VideoEncoderOptions, VideoFrame, VideoFramePayload,
    VideoFrameType,
};

/// Software encoder state for one I420 or texture-backed stream.
///
/// The encoder converts input frames into FFmpeg-owned I420 planes before
/// submission. Its `AVFrame` and packet are reused across calls; the frame is
/// cleared after every `encode` and during drop.
pub struct Encoder {
    context: *mut AVCodecContext,
    packet: *mut AVPacket,
    converter: Option<SoftwareConverter>,
    frame: *mut AVFrame,
}

// The backend is moved between worker threads, never shared concurrently.
// Raw FFmpeg pointers are owned by this value and all mutable operations are
// serialized by the caller's `&mut Encoder`.
unsafe impl Send for Encoder {}

impl Encoder {
    /// Creates a software encoder around an already-resolved FFmpeg codec.
    ///
    /// The caller must validate the options and codec pointer before calling
    /// this constructor. This is an internal constructor because
    /// [`VideoEncoder`](crate::VideoEncoder) owns the public validation and
    /// backend selection flow.
    pub fn new(
        codec: *const AVCodec,
        options: &VideoEncoderOptions,
    ) -> Result<Self, VideoEncoderError> {
        let mut this = Self {
            context: null_mut(),
            packet: null_mut(),
            converter: None,
            frame: null_mut(),
        };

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
        context.pix_fmt = AV_PIX_FMT_YUV420P;
        context.thread_count = 0;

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

    /// Converts and submits one frame.
    ///
    /// I420 input is copied into the reusable FFmpeg frame because the
    /// encoder's packet queue may retain the frame after this method returns.
    /// A D3D11 input is downloaded once by the HAL before conversion. The CPU
    /// scaler is created lazily on the first texture-backed frame, so an
    /// I420-only stream does not pay for an unused `SwsContext`.
    /// The reusable FFmpeg frame is cleared after every call, including
    /// validation and conversion failures. This keeps a failed frame from
    /// retaining its CPU allocation until a later submission.
    pub fn encode(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        let result = self.send_frame(input);

        unsafe {
            av_frame_unref(self.frame);
        }

        result
    }

    fn send_frame(&mut self, input: VideoFrame) -> Result<Poll<()>, VideoEncoderError> {
        let frame = unsafe { &mut *self.frame };

        frame.width = input.width as i32;
        frame.height = input.height as i32;
        frame.format = AV_PIX_FMT_YUV420P as i32;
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

                let y_len = (strides[0] as usize)
                    .checked_mul(input.height as usize)
                    .ok_or(VideoEncoderError::InvalidSoftwareFrame)?;
                let u_len = (strides[1] as usize)
                    .checked_mul(chroma_height)
                    .ok_or(VideoEncoderError::InvalidSoftwareFrame)?;
                let v_offset = y_len
                    .checked_add(u_len)
                    .ok_or(VideoEncoderError::InvalidSoftwareFrame)?;
                let required = v_offset
                    .checked_add(
                        (strides[2] as usize)
                            .checked_mul(chroma_height)
                            .ok_or(VideoEncoderError::InvalidSoftwareFrame)?,
                    )
                    .ok_or(VideoEncoderError::InvalidSoftwareFrame)?;

                if data.len() < required {
                    return Err(VideoEncoderError::InvalidSoftwareFrame);
                }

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
                    .to_buffer(input.width, input.height)
                    .map_err(|_| VideoEncoderError::TextureConversionFailed)?;

                if self.converter.is_none() {
                    self.converter = Some(
                        SoftwareConverter::new(input.width, input.height)
                            .map_err(|_| VideoEncoderError::CreateSoftwareConverter)?,
                    );
                }

                self.converter
                    .as_mut()
                    .expect("software converter was initialized")
                    .convert(frame, &buffer.data, buffer.row_pitch)
                    .map_err(|error| match error {
                        SoftwareConverterError::Frame => VideoEncoderError::CreateFrame,
                        SoftwareConverterError::Create => {
                            VideoEncoderError::CreateSoftwareConverter
                        }
                        SoftwareConverterError::Convert => VideoEncoderError::ConvertSoftwareFrame,
                    })?;
            }
        };

        match unsafe { avcodec_send_frame(self.context, self.frame) } {
            0 => Ok(Poll::Ready(())),
            error if error == AVERROR(EAGAIN) => Ok(Poll::Pending),
            _ => Err(VideoEncoderError::SendFrame),
        }
    }

    /// Polls one encoded packet from FFmpeg without allocating a packet.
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

    /// Updates the FFmpeg rate-control fields without reopening the codec.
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

    /// Signals end-of-input to the software encoder.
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

        if !self.packet.is_null() {
            unsafe {
                av_packet_free(&mut self.packet);
            }
        }
    }
}
