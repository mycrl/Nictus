//
//  video_encoder_factory.cpp
//  rtc
//

#include "video_encoder_factory.h"

#include "video_encoder.h"

#include "api/video_codecs/sdp_video_format.h"

namespace librtc
{

VideoEncoderFactory::VideoEncoderFactory(VideoCodecEntry codec) : _codec(codec)
{
}

std::vector<webrtc::SdpVideoFormat> VideoEncoderFactory::GetSupportedFormats() const
{
    return {webrtc::SdpVideoFormat(_codec.sdp_name)};
}

webrtc::VideoEncoderFactory::CodecSupport VideoEncoderFactory::QueryCodecSupport(
    const webrtc::SdpVideoFormat &format,
    std::optional<std::string> scalability_mode) const
{
    (void)scalability_mode;

    CodecSupport support;
    support.is_supported = format.name == _codec.sdp_name;
    return support;
}

std::unique_ptr<webrtc::VideoEncoder> VideoEncoderFactory::Create(const webrtc::Environment &env,
                                                                  const webrtc::SdpVideoFormat &format)
{
    (void)env;

    if (format.name != _codec.sdp_name)
    {
        return nullptr;
    }

    return std::make_unique<VideoEncoder>(_codec);
}

} // namespace librtc
