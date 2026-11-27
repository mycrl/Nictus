//
//  video_encoder.cpp
//  rtc
//

#include "video_encoder.h"

extern "C"
{
#include <libavcodec/avcodec.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>
#include <libavutil/imgutils.h>
}

#include "api/video/i420_buffer.h"
#include "api/video_codecs/video_codec.h"
#include "frame.h"
#include "modules/video_coding/include/video_codec_interface.h"
#include "modules/video_coding/include/video_error_codes.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace librtc
{
namespace
{

bool name_is_hardware(const std::string &name)
{
    return name.find("nvenc") != std::string::npos || name.find("qsv") != std::string::npos ||
           name.find("amf") != std::string::npos;
}

// Returns the encoder name that will actually be used, or nullptr when no
// backend is present.
const char *select_encoder(const VideoCodecEntry &codec)
{
    for (size_t i = 0; i < codec.encoder_count; ++i)
    {
        const char *name = codec.encoders[i];
        if (name && avcodec_find_encoder_by_name(name))
        {
            return name;
        }
    }

    return nullptr;
}

// Copies an I420 WebRTC frame into the encoder's own AVFrame buffer. The
// encoder keeps this frame across calls, so rows are written through linesize
// rather than aliasing the source planes.
bool copy_i420_into_av_frame(webrtc::VideoFrame &source, AVFrame *dst)
{
    webrtc::VideoFrameBuffer *buffer = source.video_frame_buffer().get();
    if (!buffer)
    {
        return false;
    }

    webrtc::scoped_refptr<webrtc::I420BufferInterface> i420 = buffer->ToI420();
    if (!i420 || dst->width != i420->width() || dst->height != i420->height())
    {
        return false;
    }

    const uint8_t *src[3] = {i420->DataY(), i420->DataU(), i420->DataV()};
    const int src_stride[3] = {i420->StrideY(), i420->StrideU(), i420->StrideV()};
    const int rows[3] = {dst->height, (dst->height + 1) / 2, (dst->height + 1) / 2};
    const int widths[3] = {dst->width, (dst->width + 1) / 2, (dst->width + 1) / 2};

    for (int plane = 0; plane < 3; ++plane)
    {
        for (int row = 0; row < rows[plane]; ++row)
        {
            std::memcpy(dst->data[plane] + static_cast<ptrdiff_t>(row) * dst->linesize[plane],
                        src[plane] + static_cast<ptrdiff_t>(row) * src_stride[plane],
                        static_cast<size_t>(widths[plane]));
        }
    }

    return true;
}

void release_d3d11_texture(void *opaque, uint8_t *)
{
    auto *lease = static_cast<D3D11FrameLease *>(opaque);
    if (lease)
    {
        lease->Release();
    }
}

void log_av_error(const char *operation, int error)
{
    char message[AV_ERROR_MAX_STRING_SIZE]{};
    av_strerror(error, message, sizeof(message));
    fprintf(stderr, "[librtc] %s failed: %d (%s)\n", operation, error, message);
}

} // namespace

VideoEncoder::VideoEncoder(VideoCodecEntry codec) : _codec(codec)
{
}

VideoEncoder::~VideoEncoder()
{
    Release();
}

bool VideoEncoder::IsSupported(const VideoCodecEntry &codec)
{
    return select_encoder(codec) != nullptr;
}

int VideoEncoder::InitEncode(const webrtc::VideoCodec *settings, const Settings &options)
{
    (void)options;

    if (!settings)
    {
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    Release();

    const int framerate = static_cast<int>(settings->maxFramerate ? settings->maxFramerate : 30);
    _width = static_cast<int>(settings->width);
    _height = static_cast<int>(settings->height);
    _framerate = framerate;
    _bitrate = static_cast<int64_t>(settings->startBitrate ? settings->startBitrate : settings->maxBitrate) * 1000;
    _min_bitrate = static_cast<int64_t>(settings->minBitrate) * 1000;
    return WEBRTC_VIDEO_CODEC_OK;
}

bool VideoEncoder::EnsureContext(bool native, ID3D11Device *device)
{
    if (_context)
    {
        return _native == native;
    }

    _native = native;
    if (native && device)
    {
        _hw_device = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
        if (!_hw_device)
        {
            fprintf(stderr, "[librtc] av_hwdevice_ctx_alloc failed\n");
            return false;
        }

        auto *device_context = reinterpret_cast<AVHWDeviceContext *>(_hw_device->data);
        auto *d3d11 = reinterpret_cast<AVD3D11VADeviceContext *>(device_context->hwctx);
        device->AddRef();
        d3d11->device = device;
        d3d11->BindFlags = D3D11_BIND_RENDER_TARGET;
        if (av_hwdevice_ctx_init(_hw_device) < 0)
        {
            fprintf(stderr, "[librtc] av_hwdevice_ctx_init failed\n");
            return false;
        }

        _hw_frames = av_hwframe_ctx_alloc(_hw_device);
        if (!_hw_frames)
        {
            fprintf(stderr, "[librtc] av_hwframe_ctx_alloc failed\n");
            return false;
        }

        auto *frames = reinterpret_cast<AVHWFramesContext *>(_hw_frames->data);
        frames->format = AV_PIX_FMT_D3D11;
        frames->sw_format = AV_PIX_FMT_NV12;
        frames->width = _width;
        frames->height = _height;
        // Frames are supplied by the capture/convert pipeline. An empty pool
        // avoids allocating an unrelated NV12 texture array here.
        frames->initial_pool_size = 0;
        const int frames_result = av_hwframe_ctx_init(_hw_frames);
        if (frames_result < 0)
        {
            log_av_error("av_hwframe_ctx_init", frames_result);
            return false;
        }
    }
    else
    {
        _native = false;
    }

    return OpenContext();
}

bool VideoEncoder::OpenContext()
{
    const char *name = select_encoder(_codec);
    if (!name)
    {
        return false;
    }

    const AVCodec *codec = avcodec_find_encoder_by_name(name);
    AVCodecContext *context = avcodec_alloc_context3(codec);
    if (!context)
    {
        return false;
    }

    context->width = _width;
    context->height = _height;
    context->time_base = AVRational{1, 90000};
    context->framerate = AVRational{_framerate, 1};
    context->pix_fmt = _native ? AV_PIX_FMT_D3D11 : AV_PIX_FMT_YUV420P;
    if (_native)
    {
        context->hw_device_ctx = av_buffer_ref(_hw_device);
        context->hw_frames_ctx = av_buffer_ref(_hw_frames);
        if (!context->hw_device_ctx || !context->hw_frames_ctx)
        {
            avcodec_free_context(&context);
            return false;
        }
    }

    context->bit_rate = _bitrate;
    context->rc_max_rate = _bitrate;
    context->rc_min_rate = _min_bitrate;
    // Keep keyframes frequent enough for recovery without applying a large
    // rate-control spike every second.
    context->gop_size = _framerate * 2;
    context->max_b_frames = 0;
    context->flags |= AV_CODEC_FLAG_LOW_DELAY;
    context->thread_count = 1;
    // A one-frame VBV forces NVENC to compress every frame into an extremely
    // small budget. Half a second retains low-latency operation while allowing
    // detailed screen content to spend bits where they are visible.
    context->rc_buffer_size = _bitrate / 2;

    AVDictionary *codec_options = nullptr;
    if (name_is_hardware(name))
    {
        // p4 + ll keeps real-time operation but avoids the quality collapse of
        // the fastest preset and ultra-low-latency tuning mode.
        av_dict_set(&codec_options, "preset", "p4", 0);
        av_dict_set(&codec_options, "tune", "ll", 0);
        av_dict_set(&codec_options, "zerolatency", "1", 0);
        av_dict_set(&codec_options, "delay", "0", 0);
        av_dict_set(&codec_options, "rc", "cbr", 0);
        av_dict_set(&codec_options, "rc-lookahead", "0", 0);
        av_dict_set(&codec_options, "forced-idr", "1", 0);
        av_dict_set(&codec_options, "strict_gop", "1", 0);
        av_dict_set(&codec_options, "spatial-aq", "1", 0);
        av_dict_set(&codec_options, "temporal-aq", "1", 0);
        av_dict_set(&codec_options, "aq-strength", "8", 0);
        av_dict_set(&codec_options, "multipass", "qres", 0);
    }

    if (_codec.type == RTCVideoCodecTypeH264)
    {
        context->profile = AV_PROFILE_H264_HIGH;
        av_dict_set(&codec_options, "profile", "high", 0);
        av_dict_set(&codec_options, "coder", "cabac", 0);
    }

    const int open_result = avcodec_open2(context, codec, &codec_options);
    if (open_result < 0)
    {
        log_av_error("avcodec_open2", open_result);
        av_dict_free(&codec_options);
        avcodec_free_context(&context);
        return false;
    }

    av_dict_free(&codec_options);

    AVFrame *frame = av_frame_alloc();
    if (!frame)
    {
        avcodec_free_context(&context);
        return false;
    }

    AVPacket *packet = av_packet_alloc();
    if (!packet)
    {
        av_frame_free(&frame);
        avcodec_free_context(&context);
        return false;
    }

    if (!_native)
    {
        frame->format = context->pix_fmt;
        frame->width = context->width;
        frame->height = context->height;

        if (av_frame_get_buffer(frame, 32) < 0)
        {
            av_packet_free(&packet);
            av_frame_free(&frame);
            avcodec_free_context(&context);
            return false;
        }
    }

    _context = context;
    _frame = frame;
    _packet = packet;
    return true;
}

int32_t VideoEncoder::RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback *callback)
{
    _callback = callback;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t VideoEncoder::Release()
{
    if (_packet)
    {
        av_packet_free(&_packet);
    }

    if (_frame)
    {
        av_frame_free(&_frame);
    }

    if (_context)
    {
        avcodec_free_context(&_context);
    }

    clear_shared_d3d11_texture_cache();

    if (_hw_frames)
    {
        av_buffer_unref(&_hw_frames);
    }

    if (_hw_device)
    {
        av_buffer_unref(&_hw_device);
    }

    _native = false;
    _callback = nullptr;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t VideoEncoder::Encode(const webrtc::VideoFrame &frame, const std::vector<webrtc::VideoFrameType> *frame_types)
{
    auto *native = dynamic_cast<NativeVideoFrameBuffer *>(frame.video_frame_buffer().get());
    const bool is_d3d11 = native && native->is_d3d11();
    if (!EnsureContext(is_d3d11, is_d3d11 ? native->d3d11_device() : nullptr))
    {
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    if (is_d3d11)
    {
        return EncodeNative(*native, frame, frame_types);
    }

    if (!_frame)
    {
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    if (av_frame_make_writable(_frame) < 0)
    {
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    // ToI420 is non-const, so work on a local copy of the handle.
    webrtc::VideoFrame source = frame;
    if (!copy_i420_into_av_frame(source, _frame))
    {
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    _frame->pts = frame.timestamp_us() * 90 / 1000;

    const bool key_frame =
        frame_types && !frame_types->empty() && (*frame_types)[0] == webrtc::VideoFrameType::kVideoFrameKey;
    _frame->pict_type = key_frame ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
    _frame->flags = key_frame ? AV_FRAME_FLAG_KEY : 0;

    if (avcodec_send_frame(_context, _frame) < 0)
    {
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    return DrainPackets(frame);
}

int32_t VideoEncoder::EncodeNative(NativeVideoFrameBuffer &native,
                                   const webrtc::VideoFrame &source,
                                   const std::vector<webrtc::VideoFrameType> *frame_types)
{
    auto *texture = native.d3d11_texture();
    if (!texture || source.width() != _width || source.height() != _height)
    {
        fprintf(stderr,
                "[librtc] invalid native frame: texture=%p source=%ux%u encoder=%dx%d\n",
                texture,
                source.width(),
                source.height(),
                _width,
                _height);
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    AVFrame *frame = av_frame_alloc();
    if (!frame)
    {
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }

    frame->format = AV_PIX_FMT_D3D11;
    frame->width = source.width();
    frame->height = source.height();
    frame->hw_frames_ctx = av_buffer_ref(_hw_frames);
    if (!frame->hw_frames_ctx)
    {
        av_frame_free(&frame);
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }
    frame->pts = source.timestamp_us() * 90 / 1000;
    frame->pict_type =
        frame_types && !frame_types->empty() && (*frame_types)[0] == webrtc::VideoFrameType::kVideoFrameKey
            ? AV_PICTURE_TYPE_I
            : AV_PICTURE_TYPE_NONE;
    frame->flags = frame->pict_type == AV_PICTURE_TYPE_I ? AV_FRAME_FLAG_KEY : 0;

    auto *lease = native.take_frame_lease();
    if (!lease)
    {
        av_frame_free(&frame);
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }
    frame->buf[0] = av_buffer_create(reinterpret_cast<uint8_t *>(texture), 1, release_d3d11_texture, lease, 0);
    if (!frame->buf[0])
    {
        lease->Release();
        av_frame_free(&frame);
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }

    frame->data[0] = reinterpret_cast<uint8_t *>(texture);
    frame->data[1] = reinterpret_cast<uint8_t *>(static_cast<intptr_t>(native.d3d11_array_index()));
    frame->extended_data = frame->data;

    const int send_result = avcodec_send_frame(_context, frame);
    av_frame_free(&frame);
    if (send_result < 0)
    {
        log_av_error("avcodec_send_frame(native)", send_result);
        return WEBRTC_VIDEO_CODEC_ERROR;
    }

    return DrainPackets(source);
}

void VideoEncoder::SetRates(const RateControlParameters &parameters)
{
    _bitrate = std::max<int64_t>(parameters.bitrate.get_sum_bps(), _min_bitrate);
    _framerate = static_cast<int>(parameters.framerate_fps);
    if (!_context || _bitrate == 0)
    {
        return;
    }

    _context->bit_rate = _bitrate;
    _context->rc_max_rate = _bitrate;
    _context->rc_min_rate = _bitrate * 3 / 5;
    _context->rc_buffer_size = _bitrate / 2;
    _context->framerate = AVRational{static_cast<int>(parameters.framerate_fps), 1};
}

webrtc::VideoEncoder::EncoderInfo VideoEncoder::GetEncoderInfo() const
{
    EncoderInfo info;
    const char *name = select_encoder(_codec);
    info.implementation_name = name ? std::string(name) : std::string("ffmpeg");
    info.is_hardware_accelerated = name && name_is_hardware(info.implementation_name);
    // WebRTC drops frames when it cannot align the resolution to what the
    // encoder accepts, and an unset alignment is treated as unusable.
    info.requested_resolution_alignment = 1;
    info.supports_native_handle = name && name_is_hardware(info.implementation_name);
    // NVENC owns its rate control. Without this flag WebRTC runs its own frame
    // dropper on top, which throttles the stream down to almost nothing because
    // the first frames produce no output packet.
    info.has_trusted_rate_controller = name && name_is_hardware(info.implementation_name);
    return info;
}

int32_t VideoEncoder::DrainPackets(const webrtc::VideoFrame &source)
{
    if (!_packet)
    {
        return WEBRTC_VIDEO_CODEC_MEMORY;
    }

    int32_t result = WEBRTC_VIDEO_CODEC_OK;
    while (avcodec_receive_packet(_context, _packet) == 0)
    {
        if (_callback)
        {
            webrtc::EncodedImage image;
            image.SetEncodedData(webrtc::EncodedImageBuffer::Create(_packet->data, static_cast<size_t>(_packet->size)));
            image._encodedWidth = static_cast<uint32_t>(_context->width);
            image._encodedHeight = static_cast<uint32_t>(_context->height);
            image.SetRtpTimestamp(source.rtp_timestamp());
            image._frameType = (_packet->flags & AV_PKT_FLAG_KEY) ? webrtc::VideoFrameType::kVideoFrameKey
                                                                  : webrtc::VideoFrameType::kVideoFrameDelta;

            webrtc::CodecSpecificInfo codec_info;
            codec_info.codecType = webrtc::PayloadStringToCodecType(_codec.sdp_name);
            codec_info.end_of_picture = true;
            if (_callback->OnEncodedImage(image, &codec_info).error != webrtc::EncodedImageCallback::Result::OK)
            {
                result = WEBRTC_VIDEO_CODEC_ERROR;
            }
        }

        av_packet_unref(_packet);
    }

    return result;
}

} // namespace librtc
