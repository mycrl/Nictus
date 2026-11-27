//
//  video_decoder_factory.cpp
//  rtc
//

#include "video_decoder_factory.h"

#include "video_decoder.h"

#include "api/video_codecs/sdp_video_format.h"

namespace librtc
{

VideoDecoderFactory::VideoDecoderFactory(VideoCodecEntry codec) : _codec(codec)
{
}

std::vector<webrtc::SdpVideoFormat> VideoDecoderFactory::GetSupportedFormats() const
{
    return {webrtc::SdpVideoFormat(_codec.sdp_name)};
}

std::unique_ptr<webrtc::VideoDecoder> VideoDecoderFactory::Create(const webrtc::Environment &env,
                                                                  const webrtc::SdpVideoFormat &format)
{
    (void)env;

    if (format.name != _codec.sdp_name)
    {
        return nullptr;
    }

    return std::make_unique<VideoDecoder>(_codec);
}

} // namespace librtc
