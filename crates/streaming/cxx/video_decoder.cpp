//
//  video_decoder.cpp
//  rtc
//

#include "video_decoder.h"

extern "C"
{
#include <libavcodec/avcodec.h>
#include <libavutil/imgutils.h>
}

#include "api/video/i420_buffer.h"
#include "api/video/video_frame_buffer.h"
#include "frame.h"
#include "modules/video_coding/include/video_error_codes.h"
#include "rtc_internal.h"

#include <cstring>

namespace librtc
{

namespace
{

// Returns the decoder name that will actually be used, or nullptr when no
// backend is present.
const char *select_decoder(const VideoCodecEntry &codec)
{
    for (size_t i = 0; i < codec.decoder_count; ++i)
    {
        const char *name = codec.decoders[i];
        if (name && avcodec_find_decoder_by_name(name))
        {
            return name;
        }
    }

    return nullptr;
}

// Whether this decoder name produces hardware surfaces.
bool is_hardware_decoder(const char *name)
{
    const std::string value(name ? name : "");
    return value.find("cuvid") != std::string::npos;
}

// Wraps one decoded AVFrame as a WebRTC I420 frame. Formats other than I420 and
// NV12 are rejected rather than converted, so a wrong pixel format fails
// visibly instead of silently costing a copy.
webrtc::scoped_refptr<webrtc::I420Buffer> av_frame_into_i420(const AVFrame *frame)
{
    webrtc::scoped_refptr<webrtc::I420Buffer> buffer = webrtc::I420Buffer::Create(frame->width, frame->height);
    if (!buffer)
    {
        return nullptr;
    }

    if (frame->format == AV_PIX_FMT_YUV420P)
    {
        for (int plane = 0; plane < 3; ++plane)
        {
            const int plane_width = plane == 0 ? frame->width : (frame->width + 1) / 2;
            const int plane_height = plane == 0 ? frame->height : (frame->height + 1) / 2;
            uint8_t *destination = plane == 0   ? buffer->MutableDataY()
                                   : plane == 1 ? buffer->MutableDataU()
                                                : buffer->MutableDataV();
            const int destination_stride = plane == 0   ? buffer->StrideY()
                                           : plane == 1 ? buffer->StrideU()
                                                        : buffer->StrideV();

            for (int row = 0; row < plane_height; ++row)
            {
                std::memcpy(destination + static_cast<ptrdiff_t>(row) * destination_stride,
                            frame->data[plane] + static_cast<ptrdiff_t>(row) * frame->linesize[plane],
                            static_cast<size_t>(plane_width));
            }
        }

        return buffer;
    }

    if (frame->format == AV_PIX_FMT_NV12)
    {
        for (int row = 0; row < frame->height; ++row)
        {
            std::memcpy(buffer->MutableDataY() + static_cast<ptrdiff_t>(row) * buffer->StrideY(),
                        frame->data[0] + static_cast<ptrdiff_t>(row) * frame->linesize[0],
                        static_cast<size_t>(frame->width));
        }

        const int chroma_height = (frame->height + 1) / 2;
        const int chroma_width = (frame->width + 1) / 2;
        for (int row = 0; row < chroma_height; ++row)
        {
            const uint8_t *source = frame->data[1] + static_cast<ptrdiff_t>(row) * frame->linesize[1];
            for (int column = 0; column < chroma_width; ++column)
            {
                buffer->MutableDataU()[static_cast<ptrdiff_t>(row) * buffer->StrideU() + column] = source[column * 2];
                buffer->MutableDataV()[static_cast<ptrdiff_t>(row) * buffer->StrideV() + column] =
                    source[column * 2 + 1];
            }
        }

        return buffer;
    }

    return nullptr;
}

} // namespace

VideoDecoder::VideoDecoder(VideoCodecEntry codec) : _codec(codec)
{
}

VideoDecoder::~VideoDecoder()
{
    Release();
}

bool VideoDecoder::IsSupported(const VideoCodecEntry &codec)
{
    return select_decoder(codec) != nullptr;
}

bool VideoDecoder::EnsureDecoder()
{
    if (_context)
    {
        return true;
    }

    const char *name = select_decoder(_codec);
    if (!name)
    {
        return false;
    }

    const AVCodec *codec = avcodec_find_decoder_by_name(name);
    AVCodecContext *context = avcodec_alloc_context3(codec);
    if (!context)
    {
        return false;
    }

    // Hardware decoders write CUDA surfaces, which is what the zero-copy path
    // needs. A software decoder stays on AV_PIX_FMT_YUV420P.
    if (is_hardware_decoder(name))
    {
        AVBufferRef *device = _hardware.Get(AV_HWDEVICE_TYPE_CUDA);
        if (device)
        {
            context->hw_device_ctx = av_buffer_ref(device);
            if (!context->hw_device_ctx)
            {
                avcodec_free_context(&context);
                return false;
            }

            // Ask FFmpeg to hand back the device surfaces rather than copying
            // them to system memory.
            context->get_format = [](AVCodecContext *, const enum AVPixelFormat *formats)
            {
                for (const enum AVPixelFormat *format = formats; *format != AV_PIX_FMT_NONE; ++format)
                {
                    if (*format == AV_PIX_FMT_CUDA)
                    {
                        return *format;
                    }
                }

                // Fall back to whatever FFmpeg offers first.
                return formats[0];
            };
            _hardware_decoding = true;
        }
    }

    context->flags |= AV_CODEC_FLAG_LOW_DELAY;
    context->flags2 |= AV_CODEC_FLAG2_FAST;
    context->thread_count = 1;
    context->max_b_frames = 0;
    context->extra_hw_frames = 8;
    context->pkt_timebase = AVRational{1, 90000};

    if (!_hardware_decoding)
    {
        context->pix_fmt = AV_PIX_FMT_YUV420P;
    }

    const int open_result = avcodec_open2(context, codec, nullptr);
    if (open_result < 0)
    {
        avcodec_free_context(&context);
        _hardware_decoding = false;
        return false;
    }

    _packet = av_packet_alloc();
    if (!_packet)
    {
        avcodec_free_context(&context);
        _hardware_decoding = false;
        return false;
    }

    _context = context;
    return true;
}

bool VideoDecoder::Configure(const Settings &settings)
{
    (void)settings;
    return EnsureDecoder();
}

int32_t VideoDecoder::RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback *callback)
{
    _callback = callback;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t VideoDecoder::Release()
{
    if (_packet)
    {
        av_packet_free(&_packet);
    }

    if (_context)
    {
        avcodec_free_context(&_context);
    }

    _callback = nullptr;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t VideoDecoder::Decode(const webrtc::EncodedImage &input, bool missing_frames, int64_t render_time_ms)
{
    if (missing_frames)
    {
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    if (!EnsureDecoder())
    {
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    if (!input.data() || input.size() == 0)
    {
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    if (!_packet)
    {
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }

    // FFmpeg borrows the packet payload for the duration of the call only, so the
    // buffer does not need to outlive it.
    _packet->data = const_cast<uint8_t *>(input.data());
    _packet->size = static_cast<int>(input.size());
    _packet->pts = static_cast<int64_t>(input.RtpTimestamp());

    int sent = avcodec_send_packet(_context, _packet);
    if (sent == AVERROR(EAGAIN))
    {
        const int32_t drain_result = DrainFrames(input, render_time_ms);
        if (drain_result != WEBRTC_VIDEO_CODEC_OK)
        {
            av_packet_unref(_packet);
            return drain_result;
        }

        sent = avcodec_send_packet(_context, _packet);
    }
    av_packet_unref(_packet);
    if (sent < 0)
    {
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    return DrainFrames(input, render_time_ms);
}

const char *VideoDecoder::ImplementationName() const
{
    const char *name = select_decoder(_codec);
    _implementation_name = name ? name : "ffmpeg";
    return _implementation_name.c_str();
}

int32_t VideoDecoder::DrainFrames(const webrtc::EncodedImage &input, int64_t render_time_ms)
{
    AVFrame *frame = av_frame_alloc();
    if (!frame)
    {
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }

    int32_t result = WEBRTC_VIDEO_CODEC_OK;

    while (avcodec_receive_frame(_context, frame) == 0)
    {
        // A hardware frame goes out as an opaque handle so the renderer keeps the
        // pixels on the GPU. Anything else is copied into I420 as before.
        if (_hardware_decoding && frame->hw_frames_ctx)
        {
            RTCNativeVideoHandle *handle = CreateNativeHandleFromFrame(frame);
            if (!handle)
            {
                result = WEBRTC_VIDEO_CODEC_ERROR;
                av_frame_unref(frame);
                continue;
            }

            if (_callback)
            {
                DeliverNativeFrame(handle, input, render_time_ms);
            }

            // The callback took its own reference through the wrapper, and the
            // handle held one for the decoder. Drop ours either way.
            rtc_free_native_video_frame(handle);

            av_frame_unref(frame);
            continue;
        }

        webrtc::scoped_refptr<webrtc::I420Buffer> buffer = av_frame_into_i420(frame);
        if (!buffer)
        {
            result = WEBRTC_VIDEO_CODEC_ERROR;
            av_frame_unref(frame);
            continue;
        }

        webrtc::VideoFrame video = webrtc::VideoFrame::Builder()
                                       .set_video_frame_buffer(buffer)
                                       .set_timestamp_rtp(input.RtpTimestamp())
                                       .set_timestamp_ms(render_time_ms)
                                       .set_rotation(webrtc::kVideoRotation_0)
                                       .build();

        if (_callback)
        {
            _callback->Decoded(video);
        }

        av_frame_unref(frame);
    }

    av_frame_free(&frame);
    return result;
}

void VideoDecoder::DeliverNativeFrame(RTCNativeVideoHandle *handle,
                                      const webrtc::EncodedImage &input,
                                      int64_t render_time_ms)
{
    auto buffer = NativeVideoFrameBuffer::Create(static_cast<int>(handle->width), static_cast<int>(handle->height));
    if (!buffer)
    {
        return;
    }

    // The buffer owns a reference so the handle outlives this callback. The
    // decoder releases its own reference right after delivering.
    rtc_retain_native_video_frame(handle);
    buffer->set_native_handle(handle);

    webrtc::VideoFrame video = webrtc::VideoFrame::Builder()
                                   .set_video_frame_buffer(buffer)
                                   .set_timestamp_rtp(input.RtpTimestamp())
                                   .set_timestamp_ms(render_time_ms)
                                   .set_rotation(webrtc::kVideoRotation_0)
                                   .build();

    _callback->Decoded(video);
}

} // namespace librtc
