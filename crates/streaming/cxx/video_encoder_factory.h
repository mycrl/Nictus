//
//  video_encoder_factory.h
//  rtc
//
//  WebRTC encoder factory for one selected codec. librtc builds this itself
//  instead of accepting a factory from the caller, so codec decisions stay in
//  the catalog.
//

#ifndef LIBRTC_VIDEO_ENCODER_FACTORY_H
#define LIBRTC_VIDEO_ENCODER_FACTORY_H
#pragma once

#include "api/video_codecs/video_encoder_factory.h"
#include "codec.h"

#include <optional>
#include <string>
#include <vector>

namespace librtc
{

/**
 * Serves exactly one codec to WebRTC.
 *
 * Returns nullptr from Create when the requested format is not the selected
 * codec, which keeps a misconfigured SDP from silently picking a different
 * encoder.
 */
class VideoEncoderFactory final : public webrtc::VideoEncoderFactory
{
  public:
    explicit VideoEncoderFactory(VideoCodecEntry codec);

    std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override;

    CodecSupport QueryCodecSupport(const webrtc::SdpVideoFormat &format,
                                   std::optional<std::string> scalability_mode) const override;

    std::unique_ptr<webrtc::VideoEncoder> Create(const webrtc::Environment &env,
                                                 const webrtc::SdpVideoFormat &format) override;

  private:
    VideoCodecEntry _codec;
};

} // namespace librtc

#endif // LIBRTC_VIDEO_ENCODER_FACTORY_H
