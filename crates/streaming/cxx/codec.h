//
//  codec.h
//  librtc
//
//  C++ WebRTC adapters for the Rust codec implementation.
//

#ifndef LIBRTC_CODEC_H
#define LIBRTC_CODEC_H
#pragma once

#include "rtc.h"

#include "api/video_codecs/video_decoder.h"
#include "api/video_codecs/video_decoder_factory.h"
#include "api/video_codecs/video_encoder.h"
#include "api/video_codecs/video_encoder_factory.h"

#include <atomic>
#include <memory>
#include <mutex>
#include <optional>
#include <vector>

namespace librtc
{

/**
 * WebRTC encoder factory backed by one Rust codec factory.
 *
 * The constructor receives a factory interface supplied by Rust. Calls are
 * dispatched through the interface method table.
 */
class IVideoEncoderFactory final : public webrtc::VideoEncoderFactory
{
  public:
    explicit IVideoEncoderFactory(ICodecVideoEncoderFactory *factory);
    ~IVideoEncoderFactory() override;

    std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override;

    CodecSupport QueryCodecSupport(const webrtc::SdpVideoFormat &format,
                                   std::optional<std::string> scalability_mode,
                                   std::optional<webrtc::Resolution> resolution) const override;

    std::unique_ptr<webrtc::VideoEncoder> Create(const webrtc::Environment &env,
                                                 const webrtc::SdpVideoFormat &format) override;

  private:
    ICodecVideoEncoderFactory *_factory = nullptr;
};

/**
 * WebRTC video encoder that forwards frame and rate-control operations to Rust.
 *
 * The adapter owns the Rust encoder handle. After encode returns, it pulls all
 * available packets from Rust and delivers them to WebRTC's local callback.
 */
class IVideoEncoder final : public webrtc::VideoEncoder
{
  public:
    IVideoEncoder(ICodecVideoEncoder *encoder, ICodecVideoCodecId codec);
    ~IVideoEncoder() override;

    int InitEncode(const webrtc::VideoCodec *codec_settings, const VideoEncoder::Settings &settings) override;

    int32_t InitEncode(const webrtc::VideoCodec *codec_settings,
                       int32_t number_of_cores,
                       size_t max_payload_size) override;

    int32_t RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback *callback) override;

    int32_t Release() override;

    int32_t Encode(const webrtc::VideoFrame &frame, const std::vector<webrtc::VideoFrameType> *frame_types) override;

    void SetRates(const RateControlParameters &parameters) override;

    EncoderInfo GetEncoderInfo() const override;

  private:
    int32_t Init(const webrtc::VideoCodec *codec_settings,
                 int number_of_cores,
                 size_t max_payload_size,
                 std::optional<int> encoder_thread_limit);

    ICodecVideoEncoder *_encoder = nullptr;
    ICodecVideoCodecId _codec;
    mutable std::mutex _callback_mutex;
    webrtc::EncodedImageCallback *_callback = nullptr;
};

/**
 * WebRTC decoder factory backed by one Rust codec factory.
 */
class IVideoDecoderFactory final : public webrtc::VideoDecoderFactory
{
  public:
    explicit IVideoDecoderFactory(ICodecVideoDecoderFactory *factory);
    ~IVideoDecoderFactory() override;

    std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override;

    CodecSupport QueryCodecSupport(const webrtc::SdpVideoFormat &format,
                                   bool reference_scaling,
                                   std::optional<webrtc::Resolution> resolution) const override;

    std::unique_ptr<webrtc::VideoDecoder> Create(const webrtc::Environment &env,
                                                 const webrtc::SdpVideoFormat &format) override;

  private:
    ICodecVideoDecoderFactory *_factory = nullptr;
};

/**
 * WebRTC video decoder that forwards compressed and decoded frame operations to
 * Rust.
 */
class IVideoDecoder final : public webrtc::VideoDecoder
{
  public:
    IVideoDecoder(ICodecVideoDecoder *decoder, ICodecVideoCodecId codec);
    ~IVideoDecoder() override;

    bool Configure(const Settings &settings) override;

    int32_t Decode(const webrtc::EncodedImage &input_image, bool missing_frames, int64_t render_time_ms) override;

    int32_t RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback *callback) override;

    int32_t Release() override;

  private:
    ICodecVideoDecoder *_decoder = nullptr;
    ICodecVideoCodecId _codec;
    mutable std::mutex _callback_mutex;
    webrtc::DecodedImageCallback *_callback = nullptr;
    std::atomic<uint32_t> _rtp_timestamp{0};
};

} // namespace librtc

#endif // LIBRTC_CODEC_H
