//
//  codec.cpp
//  librtc
//
//  WebRTC adapter implementations for the Rust codec C ABI.
//

#include "codec.h"

#include "api/video_codecs/h264_profile_level_id.h"
#include "api/video_codecs/video_codec.h"
#include "frame.h"
#include "media/base/media_constants.h"
#include "modules/video_coding/include/video_codec_interface.h"
#include "modules/video_coding/include/video_error_codes.h"

#include <algorithm>
#include <array>
#include <cstdio>
#include <limits>
#include <utility>

namespace
{
template <typename T> bool IsValidInterface(const T *value)
{
    return value && value->abi_version == LIBRTC_ABI_VERSION && value->methods && value->context;
}

int32_t ToWebRtcError(ICodecStatus status)
{
    switch (status)
    {
    case ICodecStatusOk:
        return WEBRTC_VIDEO_CODEC_OK;
    case ICodecStatusInvalidArgument:
    case ICodecStatusUnsupported:
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    case ICodecStatusClosed:
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    case ICodecStatusResourceExhausted:
        return WEBRTC_VIDEO_CODEC_MEMORY;
    case ICodecStatusPending:
        return WEBRTC_VIDEO_CODEC_OK;
    case ICodecStatusCallbackFailed:
    case ICodecStatusInternal:
    default:
        return WEBRTC_VIDEO_CODEC_ERROR;
    }
}

const char *ToSdpName(ICodecVideoCodecId codec)
{
    switch (codec)
    {
    case ICodecVideoCodecAV1:
        return "AV1";
    case ICodecVideoCodecH264:
        return "H264";
    case ICodecVideoCodecH265:
        return "H265";
    default:
        return nullptr;
    }
}

std::optional<ICodecVideoCodecId> ToCodecId(const webrtc::SdpVideoFormat &format)
{
    if (format.name == "AV1")
    {
        return ICodecVideoCodecAV1;
    }

    if (format.name == "H264")
    {
        return ICodecVideoCodecH264;
    }

    if (format.name == "H265")
    {
        return ICodecVideoCodecH265;
    }

    return std::nullopt;
}

std::optional<webrtc::SdpVideoFormat> ToCanonicalFormat(ICodecVideoCodecId codec)
{
    switch (codec)
    {
    case ICodecVideoCodecH264: {
        const auto profile_level_id = webrtc::H264ProfileLevelIdToString(
            webrtc::H264ProfileLevelId(webrtc::H264Profile::kProfileHigh, webrtc::H264Level::kLevel5_1));
        if (!profile_level_id)
        {
            return std::nullopt;
        }

        return webrtc::SdpVideoFormat(webrtc::kH264CodecName,
                                      {
                                          {webrtc::kH264FmtpProfileLevelId, *profile_level_id},
                                          {webrtc::kH264FmtpLevelAsymmetryAllowed, "1"},
                                          {webrtc::kH264FmtpPacketizationMode, "1"},
                                      });
    }
    case ICodecVideoCodecAV1:
        return webrtc::SdpVideoFormat::AV1Profile0();
    case ICodecVideoCodecH265:
        return webrtc::SdpVideoFormat::H265();
    default:
        return std::nullopt;
    }
}

bool IsSupportedFormat(const webrtc::SdpVideoFormat &format, ICodecVideoCodecId codec)
{
    const auto canonical = ToCanonicalFormat(codec);
    return canonical && format.IsSameCodec(*canonical);
}

std::optional<ICodecVideoCodecId> ToCodecId(webrtc::VideoCodecType codec)
{
    switch (codec)
    {
    case webrtc::VideoCodecType::kVideoCodecAV1:
        return ICodecVideoCodecAV1;
    case webrtc::VideoCodecType::kVideoCodecH264:
        return ICodecVideoCodecH264;
    case webrtc::VideoCodecType::kVideoCodecH265:
        return ICodecVideoCodecH265;
    default:
        return std::nullopt;
    }
}

webrtc::VideoCodecType ToWebRtcCodecType(ICodecVideoCodecId codec)
{
    return webrtc::PayloadStringToCodecType(ToSdpName(codec));
}

ICodecVideoFrameType ToCodecFrameType(webrtc::VideoFrameType type)
{
    switch (type)
    {
    case webrtc::VideoFrameType::kVideoFrameKey:
        return ICodecVideoFrameTypeKey;
    case webrtc::VideoFrameType::kVideoFrameDelta:
    default:
        return ICodecVideoFrameTypeDelta;
    }
}

webrtc::VideoFrameType ToWebRtcFrameType(ICodecVideoFrameType type)
{
    return type == ICodecVideoFrameTypeKey ? webrtc::VideoFrameType::kVideoFrameKey
                                           : webrtc::VideoFrameType::kVideoFrameDelta;
}

std::optional<ICodecSdpVideoFormat> ToCodecFormat(const webrtc::SdpVideoFormat &format)
{
    auto codec = ToCodecId(format);
    if (!codec)
    {
        return std::nullopt;
    }

    ICodecSdpVideoFormat result{};
    result.codec = *codec;
    return result;
}

std::optional<webrtc::SdpVideoFormat> ToWebRtcFormat(const ICodecSdpVideoFormat &format)
{
    return ToCanonicalFormat(format.codec);
}

std::vector<webrtc::SdpVideoFormat> ToWebRtcFormats(const ICodecVideoFormatList &formats)
{
    std::vector<webrtc::SdpVideoFormat> result;
    const size_t count = std::min(formats.count, formats.capacity);
    result.reserve(count);

    for (size_t i = 0; i < count; ++i)
    {
        if (auto format = ToWebRtcFormat(formats.items[i]))
        {
            result.push_back(std::move(*format));
        }
    }

    return result;
}

uint32_t ToBitsPerSecond(unsigned int kilobits_per_second, unsigned int fallback_kbps)
{
    const uint64_t kbps = kilobits_per_second ? kilobits_per_second : fallback_kbps;
    return static_cast<uint32_t>(std::min<uint64_t>(kbps * 1000ULL, std::numeric_limits<uint32_t>::max()));
}

ICodecEncodedImage ToCodecEncodedImage(const webrtc::EncodedImage &image)
{
    ICodecEncodedImage result{};
    result.data = image.data();
    result.data_len = image.size();
    result.type = ToCodecFrameType(image.FrameType());
    result.width = image._encodedWidth;
    result.height = image._encodedHeight;
    result.rtp_timestamp = image.RtpTimestamp();
    result.capture_timestamp_us = image.capture_time_ms_ * 1000;
    return result;
}

ICodecStatus DeliverEncodedImage(webrtc::EncodedImageCallback *callback,
                                 ICodecVideoCodecId codec,
                                 const ICodecEncodedImage &image)
{
    if (!callback)
    {
        return ICodecStatusOk;
    }

    auto buffer = webrtc::EncodedImageBuffer::Create(image.data, image.data_len);
    if (!buffer)
    {
        return ICodecStatusResourceExhausted;
    }

    webrtc::EncodedImage encoded;
    encoded.SetEncodedData(buffer);
    encoded._encodedWidth = image.width;
    encoded._encodedHeight = image.height;
    encoded.SetRtpTimestamp(image.rtp_timestamp);
    encoded.capture_time_ms_ = image.capture_timestamp_us / 1000;
    encoded.SetFrameType(ToWebRtcFrameType(image.type));

    webrtc::CodecSpecificInfo codec_info;
    codec_info.codecType = ToWebRtcCodecType(codec);
    codec_info.end_of_picture = true;
    const auto result = callback->OnEncodedImage(encoded, &codec_info);
    if (result.error != webrtc::EncodedImageCallback::Result::OK)
    {
        fprintf(stderr, "[librtc] OnEncodedImage failed: %d\n", static_cast<int>(result.error));
        return ICodecStatusCallbackFailed;
    }

    return ICodecStatusOk;
}

bool DeliverDecodedImage(webrtc::DecodedImageCallback *callback, IVideoFrame &frame, uint32_t rtp_timestamp)
{
    if (!callback)
    {
        return true;
    }

    IVideoFrame timed = frame;
    timed.rtp_timestamp = rtp_timestamp;
    auto decoded = c_video_frame_into_webrtc_video_frame(&timed);
    if (decoded && frame.buffer_type == RTCVideoFrameBufferTypeNative)
    {
        frame.native_frame.texture_owner = {};
    }

    return decoded && callback->Decoded(*decoded) == WEBRTC_VIDEO_CODEC_OK;
}

} // namespace

namespace librtc
{

IVideoEncoderFactory::IVideoEncoderFactory(ICodecVideoEncoderFactory *factory) : _factory(factory)
{
}

IVideoEncoderFactory::~IVideoEncoderFactory()
{
    if (IsValidInterface(_factory) && _factory->methods->destroy)
    {
        _factory->methods->destroy(_factory);
        _factory = nullptr;
    }
}

std::vector<webrtc::SdpVideoFormat> IVideoEncoderFactory::GetSupportedFormats() const
{
    if (!IsValidInterface(_factory) || !_factory->methods->get_supported_formats)
    {
        return {};
    }

    std::array<ICodecSdpVideoFormat, 8> items{};
    ICodecVideoFormatList formats{items.data(), items.size(), 0};
    const ICodecStatus status = _factory->methods->get_supported_formats(_factory, &formats);
    if (status != ICodecStatusOk)
    {
        return {};
    }

    auto result = ToWebRtcFormats(formats);
    return result;
}

webrtc::VideoEncoderFactory::CodecSupport IVideoEncoderFactory::QueryCodecSupport(
    const webrtc::SdpVideoFormat &format,
    std::optional<std::string> scalability_mode,
    std::optional<webrtc::Resolution> resolution) const
{
    (void)resolution;

    if (!IsValidInterface(_factory) || !_factory->methods->query_codec_support)
    {
        return {};
    }

    auto raw_format = ToCodecFormat(format);
    auto codec = ToCodecId(format);
    if (!raw_format || !codec || !IsSupportedFormat(format, *codec))
    {
        return {};
    }

    const char *mode = scalability_mode ? scalability_mode->data() : nullptr;
    const size_t mode_size = scalability_mode ? scalability_mode->size() : 0;
    ICodecCodecSupport support{};
    if (_factory->methods->query_codec_support(_factory, &*raw_format, mode, mode_size, &support) != ICodecStatusOk)
    {
        return {};
    }

    return {.is_supported = support.is_supported != 0, .is_power_efficient = support.is_power_efficient != 0};
}

std::unique_ptr<webrtc::VideoEncoder> IVideoEncoderFactory::Create(const webrtc::Environment &env,
                                                                   const webrtc::SdpVideoFormat &format)
{
    (void)env;

    if (!IsValidInterface(_factory) || !_factory->methods->create)
    {
        return nullptr;
    }

    auto raw_format = ToCodecFormat(format);
    auto codec = ToCodecId(format);
    if (!raw_format || !codec || !IsSupportedFormat(format, *codec))
    {
        return nullptr;
    }

    ICodecVideoEncoder *encoder = nullptr;
    if (_factory->methods->create(_factory, &*raw_format, &encoder) != ICodecStatusOk || !encoder)
    {
        return nullptr;
    }

    return std::make_unique<IVideoEncoder>(encoder, *codec);
}

IVideoEncoder::IVideoEncoder(ICodecVideoEncoder *encoder, ICodecVideoCodecId codec) : _encoder(encoder), _codec(codec)
{
}

IVideoEncoder::~IVideoEncoder()
{
    if (IsValidInterface(_encoder) && _encoder->methods->destroy)
    {
        _encoder->methods->destroy(_encoder);
        _encoder = nullptr;
    }
}

int IVideoEncoder::InitEncode(const webrtc::VideoCodec *codec_settings, const VideoEncoder::Settings &settings)
{
    return Init(codec_settings, settings.number_of_cores, settings.max_payload_size, settings.encoder_thread_limit);
}

int32_t IVideoEncoder::InitEncode(const webrtc::VideoCodec *codec_settings,
                                  int32_t number_of_cores,
                                  size_t max_payload_size)
{
    return Init(codec_settings, number_of_cores, max_payload_size, std::nullopt);
}

int32_t IVideoEncoder::Init(const webrtc::VideoCodec *codec_settings,
                            int number_of_cores,
                            size_t max_payload_size,
                            std::optional<int> encoder_thread_limit)
{
    if (!IsValidInterface(_encoder) || !_encoder->methods->init || !codec_settings)
    {
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    auto codec = ToCodecId(codec_settings->codecType);
    if (!codec || *codec != _codec || codec_settings->width == 0 || codec_settings->height == 0)
    {
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    ICodecVideoCodecSettings settings{};
    settings.codec = _codec;
    settings.width = codec_settings->width;
    settings.height = codec_settings->height;
    settings.start_bitrate = ToBitsPerSecond(codec_settings->startBitrate, codec_settings->maxBitrate);
    settings.max_bitrate = ToBitsPerSecond(codec_settings->maxBitrate, codec_settings->maxBitrate);
    settings.min_bitrate = ToBitsPerSecond(codec_settings->minBitrate, codec_settings->minBitrate);
    settings.max_framerate = codec_settings->maxFramerate ? codec_settings->maxFramerate : 30;
    settings.active = codec_settings->active;
    settings.qp_max = codec_settings->qpMax;
    settings.mode = codec_settings->mode == webrtc::VideoCodecMode::kScreensharing ? ICodecVideoCodecModeScreenshare
                                                                                   : ICodecVideoCodecModeRealtime;

    ICodecVideoEncoderOptions options{};
    options.number_of_cores = number_of_cores > 0 ? static_cast<uint32_t>(number_of_cores) : 0;
    options.max_payload_size = max_payload_size;
    options.has_encoder_thread_limit = encoder_thread_limit.has_value();
    options.encoder_thread_limit =
        encoder_thread_limit && *encoder_thread_limit > 0 ? static_cast<uint32_t>(*encoder_thread_limit) : 0;

    return ToWebRtcError(_encoder->methods->init(_encoder, &settings, &options));
}

int32_t IVideoEncoder::RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback *callback)
{
    if (!IsValidInterface(_encoder))
    {
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    std::lock_guard lock(_callback_mutex);
    _callback = callback;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t IVideoEncoder::Release()
{
    if (!IsValidInterface(_encoder))
    {
        return WEBRTC_VIDEO_CODEC_OK;
    }

    if (_encoder->methods->release)
    {
        _encoder->methods->release(_encoder);
    }
    {
        std::lock_guard lock(_callback_mutex);
        _callback = nullptr;
    }

    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t IVideoEncoder::Encode(const webrtc::VideoFrame &frame, const std::vector<webrtc::VideoFrameType> *frame_types)
{
    if (!IsValidInterface(_encoder) || !_encoder->methods->encode)
    {
        fprintf(stderr, "[librtc] Encode rejected: encoder interface=%d\n", IsValidInterface(_encoder) ? 1 : 0);
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    IVideoFrame raw_frame{};
    webrtc::scoped_refptr<webrtc::VideoFrameBuffer> holder;
    if (!webrtc_video_frame_into_c_video_frame(frame, &raw_frame, &holder))
    {
        auto buffer = frame.video_frame_buffer();
        fprintf(stderr,
                "[librtc] video frame conversion failed: type=%d size=%dx%d native=%d\n",
                buffer ? static_cast<int>(buffer->type()) : -1,
                frame.width(),
                frame.height(),
                dynamic_cast<NativeVideoFrameBuffer *>(buffer.get()) ? 1 : 0);
        return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }

    std::vector<ICodecVideoFrameType> types;
    if (frame_types)
    {
        types.reserve(frame_types->size());
        for (webrtc::VideoFrameType type : *frame_types)
        {
            types.push_back(ToCodecFrameType(type));
        }
    }

    const ICodecStatus encode_status =
        _encoder->methods->encode(_encoder, &raw_frame, types.empty() ? nullptr : types.data(), types.size());
    raw_frame.native_frame.texture_owner = {};
    if (encode_status != ICodecStatusOk)
    {
        fprintf(stderr, "[librtc] Encode rejected: rust encode status=%d\n", encode_status);
        return ToWebRtcError(encode_status);
    }

    webrtc::EncodedImageCallback *callback = nullptr;
    {
        std::lock_guard lock(_callback_mutex);
        callback = _callback;
    }

    while (true)
    {
        ICodecEncodedImage image{};
        if (!_encoder->methods->next_encoded_image)
        {
            fprintf(stderr, "[librtc] Encode rejected: missing packet callback\n");
            return WEBRTC_VIDEO_CODEC_ERROR;
        }

        const ICodecStatus status = _encoder->methods->next_encoded_image(_encoder, &image);
        if (status == ICodecStatusPending)
        {
            return WEBRTC_VIDEO_CODEC_OK;
        }

        if (status != ICodecStatusOk)
        {
            fprintf(stderr, "[librtc] Encode rejected: packet status=%d\n", status);
            if (_encoder->methods->free_encoded_image)
            {
                _encoder->methods->free_encoded_image(&image);
            }

            return ToWebRtcError(status);
        }

        const ICodecStatus deliver_status = DeliverEncodedImage(callback, _codec, image);
        if (_encoder->methods->free_encoded_image)
        {
            _encoder->methods->free_encoded_image(&image);
        }

        if (deliver_status != ICodecStatusOk)
        {
            fprintf(stderr, "[librtc] Encode rejected: delivery status=%d\n", deliver_status);
            return ToWebRtcError(deliver_status);
        }
    }
}

void IVideoEncoder::SetRates(const RateControlParameters &parameters)
{
    if (!IsValidInterface(_encoder) || !_encoder->methods->set_rates)
    {
        return;
    }

    ICodecRateControlParameters raw{};
    raw.target_bitrate = parameters.target_bitrate.get_sum_bps();
    raw.bitrate = parameters.bitrate.get_sum_bps();
    raw.fps = static_cast<float>(parameters.framerate_fps);
    raw.bandwidth = static_cast<uint32_t>(
        std::min<int64_t>(parameters.bandwidth_allocation.bps(), std::numeric_limits<uint32_t>::max()));
    _encoder->methods->set_rates(_encoder, &raw);
}

webrtc::VideoEncoder::EncoderInfo IVideoEncoder::GetEncoderInfo() const
{
    EncoderInfo info;
    if (!IsValidInterface(_encoder) || !_encoder->methods->get_encoder_info)
    {
        return info;
    }

    ICodecEncoderInfo raw{};
    if (_encoder->methods->get_encoder_info(_encoder, &raw) != ICodecStatusOk)
    {
        return info;
    }

    info.implementation_name.assign(raw.implementation_name);
    info.is_hardware_accelerated = raw.is_hardware_accelerated != 0;
    info.supports_native_handle = raw.supports_native_handle != 0;
    info.has_trusted_rate_controller = raw.has_trusted_rate_controller != 0;
    info.requested_resolution_alignment = std::max<uint32_t>(1, raw.requested_resolution_alignment);
    return info;
}

IVideoDecoderFactory::IVideoDecoderFactory(ICodecVideoDecoderFactory *factory) : _factory(factory)
{
}

IVideoDecoderFactory::~IVideoDecoderFactory()
{
    if (IsValidInterface(_factory) && _factory->methods->destroy)
    {
        _factory->methods->destroy(_factory);
        _factory = nullptr;
    }
}

std::vector<webrtc::SdpVideoFormat> IVideoDecoderFactory::GetSupportedFormats() const
{
    if (!IsValidInterface(_factory) || !_factory->methods->get_supported_formats)
    {
        return {};
    }

    std::array<ICodecSdpVideoFormat, 8> items{};
    ICodecVideoFormatList formats{items.data(), items.size(), 0};
    if (_factory->methods->get_supported_formats(_factory, &formats) != ICodecStatusOk)
    {
        return {};
    }

    auto result = ToWebRtcFormats(formats);
    return result;
}

webrtc::VideoDecoderFactory::CodecSupport IVideoDecoderFactory::QueryCodecSupport(
    const webrtc::SdpVideoFormat &format,
    bool reference_scaling,
    std::optional<webrtc::Resolution> resolution) const
{
    (void)format;
    (void)reference_scaling;
    (void)resolution;

    return {};
}

std::unique_ptr<webrtc::VideoDecoder> IVideoDecoderFactory::Create(const webrtc::Environment &env,
                                                                   const webrtc::SdpVideoFormat &format)
{
    (void)env;

    if (!IsValidInterface(_factory) || !_factory->methods->create)
    {
        return nullptr;
    }

    auto raw_format = ToCodecFormat(format);
    auto codec = ToCodecId(format);
    if (!raw_format || !codec)
    {
        return nullptr;
    }

    ICodecVideoDecoder *decoder = nullptr;
    if (_factory->methods->create(_factory, &*raw_format, &decoder) != ICodecStatusOk || !decoder)
    {
        return nullptr;
    }

    return std::make_unique<IVideoDecoder>(decoder, *codec);
}

IVideoDecoder::IVideoDecoder(ICodecVideoDecoder *decoder, ICodecVideoCodecId codec) : _decoder(decoder), _codec(codec)
{
}

IVideoDecoder::~IVideoDecoder()
{
    if (IsValidInterface(_decoder) && _decoder->methods->destroy)
    {
        _decoder->methods->destroy(_decoder);
        _decoder = nullptr;
    }
}

bool IVideoDecoder::Configure(const Settings &settings)
{
    if (!IsValidInterface(_decoder) || !_decoder->methods->init)
    {
        return false;
    }

    ICodecVideoDecoderSettings raw_settings{};
    raw_settings.codec = _codec;

    ICodecVideoDecoderOptions raw_options{};
    raw_options.number_of_cores =
        settings.number_of_cores() > 0 ? static_cast<uint32_t>(settings.number_of_cores()) : 0;
    raw_options.max_payload_size = 0;

    return _decoder->methods->init(_decoder, &raw_settings, &raw_options) == ICodecStatusOk;
}

int32_t IVideoDecoder::Decode(const webrtc::EncodedImage &input_image, bool missing_frames, int64_t render_time_ms)
{
    if (!IsValidInterface(_decoder) || !_decoder->methods->decode)
    {
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    _rtp_timestamp.store(input_image.RtpTimestamp(), std::memory_order_relaxed);
    const ICodecEncodedImage image = ToCodecEncodedImage(input_image);
    const ICodecStatus decode_status =
        _decoder->methods->decode(_decoder, &image, missing_frames ? 1 : 0, render_time_ms);
    if (decode_status != ICodecStatusOk)
    {
        return ToWebRtcError(decode_status);
    }

    webrtc::DecodedImageCallback *callback = nullptr;
    {
        std::lock_guard lock(_callback_mutex);
        callback = _callback;
    }

    const uint32_t rtp_timestamp = _rtp_timestamp.load(std::memory_order_relaxed);
    while (true)
    {
        IVideoFrame frame{};
        if (!_decoder->methods->next_decoded_image)
        {
            return WEBRTC_VIDEO_CODEC_ERROR;
        }

        const ICodecStatus status = _decoder->methods->next_decoded_image(_decoder, &frame);
        if (status == ICodecStatusPending)
        {
            return WEBRTC_VIDEO_CODEC_OK;
        }

        if (status != ICodecStatusOk)
        {
            if (_decoder->methods->free_video_frame)
            {
                _decoder->methods->free_video_frame(&frame);
            }

            return ToWebRtcError(status);
        }

        const bool delivered = DeliverDecodedImage(callback, frame, rtp_timestamp);
        if (_decoder->methods->free_video_frame)
        {
            _decoder->methods->free_video_frame(&frame);
        }

        if (!delivered)
        {
            return WEBRTC_VIDEO_CODEC_ERROR;
        }
    }
}

int32_t IVideoDecoder::RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback *callback)
{
    if (!IsValidInterface(_decoder))
    {
        return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }

    std::lock_guard lock(_callback_mutex);
    _callback = callback;
    return WEBRTC_VIDEO_CODEC_OK;
}

int32_t IVideoDecoder::Release()
{
    if (!IsValidInterface(_decoder))
    {
        return WEBRTC_VIDEO_CODEC_OK;
    }

    if (_decoder->methods->release)
    {
        _decoder->methods->release(_decoder);
    }
    {
        std::lock_guard lock(_callback_mutex);
        _callback = nullptr;
    }

    return WEBRTC_VIDEO_CODEC_OK;
}

} // namespace librtc
