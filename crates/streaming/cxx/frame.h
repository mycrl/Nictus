//
//  frame.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_FRAME_H
#define LIBRTC_FRAME_H
#pragma once

#include "api/video/video_frame.h"
#include "base.h"
#include "rtc.h"

#include <optional>
#include <string>

IAudioFrame *pcm_into_c_audio_frame(const int16_t *data,
                                    int sample_rate,
                                    size_t channels,
                                    size_t frames,
                                    int64_t timestamp);

bool webrtc_video_frame_into_c_video_frame(const webrtc::VideoFrame &frame,
                                           IVideoFrame *out,
                                           webrtc::scoped_refptr<webrtc::VideoFrameBuffer> *holder);

std::optional<webrtc::VideoFrame> c_video_frame_into_webrtc_video_frame(IVideoFrame *frame);

void release_native_frame_owner(IVideoFrame *frame);

/**
 * A WebRTC frame buffer that holds a GPU surface instead of CPU planes.
 *
 * C++ never reads the pixels or interprets the native handles. The frame is an
 * opaque carrier for Rust-owned texture state. ToI420 deliberately returns null
 * instead of downloading the surface.
 */
class NativeVideoFrameBuffer : public webrtc::VideoFrameBuffer
{
  public:
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> Create(int width, int height);
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> CreateNative(const RTCNativeVideoFrame *frame);

    ~NativeVideoFrameBuffer() override;

    Type type() const override;

    int width() const override;

    int height() const override;

    webrtc::scoped_refptr<webrtc::I420BufferInterface> ToI420() override;

    webrtc::scoped_refptr<VideoFrameBuffer> GetMappedFrameBuffer(std::span<Type> types) override;

    std::string storage_representation() const override;

    bool has_texture_owner() const;

    uint32_t texture_array_index() const;

    uint32_t texture_format() const;

    RTCVideoFrameOwner take_texture_owner();

    NativeVideoFrameBuffer(int width, int height);

  private:
    void ReleaseTextureOwner();

    int _width;
    int _height;
    RTCVideoFrameOwner _texture_owner{};
    uint32_t _texture_array_index = 0;
    uint32_t _texture_format = 0;
};

#endif // LIBRTC_FRAME_H
