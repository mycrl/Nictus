//
//  video_decoder.h
//  rtc
//
//  Generic WebRTC VideoDecoder backed by FFmpeg. One instance handles one codec
//  and one stream.
//

#ifndef LIBRTC_VIDEO_DECODER_H
#define LIBRTC_VIDEO_DECODER_H
#pragma once

#include "api/video_codecs/video_decoder.h"
#include "codec.h"
#include "hw_frames.h"

#include <string>

struct AVCodecContext;
struct AVFrame;
struct AVPacket;

namespace librtc
{

/**
 * Decodes one video stream through FFmpeg.
 *
 * When a hardware decoder is available the frames stay on the GPU and are
 * delivered as native handles; otherwise they arrive as I420.
 */
class VideoDecoder final : public webrtc::VideoDecoder
{
  public:
    explicit VideoDecoder(VideoCodecEntry codec);

    ~VideoDecoder() override;

    // Whether an FFmpeg decoder for `codec` exists in this build.
    static bool IsSupported(const VideoCodecEntry &codec);

    bool Configure(const Settings &settings) override;

    int32_t RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback *callback) override;

    int32_t Release() override;

    int32_t Decode(const webrtc::EncodedImage &input, bool missing_frames, int64_t render_time_ms) override;

    const char *ImplementationName() const override;

  private:
    // Creates the FFmpeg context on first use. Returns false when no backend is
    // available.
    bool EnsureDecoder();

    // Emits every queued frame to the registered callback.
    int32_t DrainFrames(const webrtc::EncodedImage &input, int64_t render_time_ms);

    // Delivers one hardware frame as a native handle.
    void DeliverNativeFrame(RTCNativeVideoHandle *handle, const webrtc::EncodedImage &input, int64_t render_time_ms);

    VideoCodecEntry _codec;
    webrtc::DecodedImageCallback *_callback = nullptr;

    // Backing storage for ImplementationName(), which returns a borrowed
    // pointer.
    mutable std::string _implementation_name;

    // Shared CUDA device, created only when a hardware decoder is used.
    HardwareDevice _hardware;

    // Whether the active context produces CUDA surfaces.
    bool _hardware_decoding = false;

    AVCodecContext *_context = nullptr;
    AVPacket *_packet = nullptr;
};

} // namespace librtc

#endif // LIBRTC_VIDEO_DECODER_H
