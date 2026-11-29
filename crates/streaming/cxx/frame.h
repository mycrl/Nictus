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

#include <d3d11.h>
#include <optional>
#include <string>

IAudioFrame *pcm_into_c_audio_frame(const int16_t *data,
                                    int sample_rate,
                                    size_t channels,
                                    size_t frames,
                                    int64_t timestamp);

bool webrtc_video_frame_into_c_video_frame(const webrtc::VideoFrame &frame,
                                           IVideoFrame *out,
                                           webrtc::scoped_refptr<webrtc::VideoFrameBuffer> *holder,
                                           bool take_texture_lease = false);

std::optional<webrtc::VideoFrame> c_video_frame_into_webrtc_video_frame(const IVideoFrame *frame);

/**
 * A WebRTC frame buffer that holds a GPU surface instead of CPU planes.
 *
 * C++ never reads the pixels. The frame is a carrier for the D3D11 texture and
 * the Rust pool lease; the Rust codec imports it onto the encoder device.
 * ToI420 deliberately returns null instead of downloading the surface.
 */
class NativeVideoFrameBuffer : public webrtc::VideoFrameBuffer
{
  public:
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> Create(int width, int height);
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> CreateD3D11(const RTCNativeVideoFrame *frame);

    ~NativeVideoFrameBuffer() override;

    Type type() const override;

    int width() const override;

    int height() const override;

    webrtc::scoped_refptr<webrtc::I420BufferInterface> ToI420() override;

    webrtc::scoped_refptr<VideoFrameBuffer> GetMappedFrameBuffer(std::span<Type> types) override;

    std::string storage_representation() const override;

    bool is_d3d11() const;

    ID3D11Device *d3d11_device() const;

    ID3D11Texture2D *d3d11_texture() const;

    uint32_t d3d11_array_index() const;

    uint32_t d3d11_format() const;

    const RTCVideoFrameLease &texture_lease() const;

    RTCVideoFrameLease take_texture_lease();

    NativeVideoFrameBuffer(int width, int height);

  private:
    void ReleaseD3D11();

    int _width;
    int _height;
    ID3D11Device *_d3d11_device = nullptr;
    ID3D11Texture2D *_d3d11_texture = nullptr;
    RTCVideoFrameLease _texture_lease{};
    uint32_t _d3d11_array_index = 0;
    uint32_t _d3d11_format = 0;
};

#endif // LIBRTC_FRAME_H
