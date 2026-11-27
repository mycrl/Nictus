//
//  video_decoder_factory.h
//  rtc
//
//  WebRTC decoder factory for one selected codec. librtc builds this itself so
//  the codec catalog stays the single source of truth.
//

#ifndef LIBRTC_VIDEO_DECODER_FACTORY_H
#define LIBRTC_VIDEO_DECODER_FACTORY_H
#pragma once

#include "api/video_codecs/video_decoder_factory.h"
#include "codec.h"

#include <vector>

namespace librtc
{

/**
 * Serves exactly one codec to WebRTC.
 *
 * Returns nullptr from Create when the requested format is not the selected
 * codec.
 */
class VideoDecoderFactory final : public webrtc::VideoDecoderFactory
{
  public:
    explicit VideoDecoderFactory(VideoCodecEntry codec);

    std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override;

    std::unique_ptr<webrtc::VideoDecoder> Create(const webrtc::Environment &env,
                                                 const webrtc::SdpVideoFormat &format) override;

  private:
    VideoCodecEntry _codec;
};

} // namespace librtc

#endif // LIBRTC_VIDEO_DECODER_FACTORY_H
