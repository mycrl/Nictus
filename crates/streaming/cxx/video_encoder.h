//
//  video_encoder.h
//  rtc
//
//  Generic WebRTC VideoEncoder backed by FFmpeg. One instance handles one codec
//  and one stream; the codec itself comes from the catalog.
//

#ifndef LIBRTC_VIDEO_ENCODER_H
#define LIBRTC_VIDEO_ENCODER_H
#pragma once

#include "api/video_codecs/video_encoder.h"
#include "codec.h"

#include <d3d11.h>
#include <vector>

struct AVCodecContext;
struct AVBufferRef;
struct AVFrame;
struct AVPacket;

class NativeVideoFrameBuffer;

namespace librtc
{

/**
 * Encodes one video stream through FFmpeg.
 *
 * The FFmpeg context is created lazily in InitEncode, once WebRTC supplies the
 * frame geometry and bitrate. Until then the object holds only the codec
 * selection.
 */
class VideoEncoder final : public webrtc::VideoEncoder
{
  public:
    explicit VideoEncoder(VideoCodecEntry codec);

    ~VideoEncoder() override;

    // Whether an FFmpeg encoder for `codec` exists in this build.
    static bool IsSupported(const VideoCodecEntry &codec);

    int InitEncode(const webrtc::VideoCodec *settings, const Settings &options) override;

    int32_t RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback *callback) override;

    int32_t Release() override;

    int32_t Encode(const webrtc::VideoFrame &frame, const std::vector<webrtc::VideoFrameType> *frame_types) override;

    void SetRates(const RateControlParameters &parameters) override;

    EncoderInfo GetEncoderInfo() const override;

  private:
    bool EnsureContext(bool native, ID3D11Device *device);

    bool OpenContext();

    int32_t EncodeNative(NativeVideoFrameBuffer &frame,
                         const webrtc::VideoFrame &source,
                         const std::vector<webrtc::VideoFrameType> *frame_types);

    // Drains pending packets into the registered callback. Returns a WebRTC
    // status code.
    int32_t DrainPackets(const webrtc::VideoFrame &source);

    VideoCodecEntry _codec;
    webrtc::EncodedImageCallback *_callback = nullptr;

    AVCodecContext *_context = nullptr;
    AVBufferRef *_hw_device = nullptr;
    AVBufferRef *_hw_frames = nullptr;
    AVFrame *_frame = nullptr;
    AVPacket *_packet = nullptr;
    bool _native = false;
    int _width = 0;
    int _height = 0;
    int _framerate = 30;
    int64_t _bitrate = 0;
    int64_t _min_bitrate = 0;
};

} // namespace librtc

#endif // LIBRTC_VIDEO_ENCODER_H
