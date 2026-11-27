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

#include <atomic>
#include <d3d11.h>
#include <optional>
#include <string>

struct IDXGIKeyedMutex;

class D3D11FrameLease
{
  public:
    D3D11FrameLease(ID3D11Texture2D *texture, IDXGIKeyedMutex *mutex, void (*release)(void *), void *release_context);
    ~D3D11FrameLease();

    void AddRef();
    void Release();

    ID3D11Texture2D *texture() const;

  private:
    std::atomic<uint32_t> _references{1};
    ID3D11Texture2D *_texture;
    IDXGIKeyedMutex *_mutex;
    void (*_release)(void *);
    void *_release_context;
};

IAudioFrame *pcm_into_c_audio_frame(const int16_t *data,
                                    int sample_rate,
                                    size_t channels,
                                    size_t frames,
                                    int64_t timestamp);

bool webrtc_video_frame_into_c_video_frame(const webrtc::VideoFrame &frame,
                                           IVideoFrame *out,
                                           webrtc::scoped_refptr<webrtc::VideoFrameBuffer> *holder);

std::optional<webrtc::VideoFrame> c_video_frame_into_webrtc_video_frame(const IVideoFrame *frame);

// Builds a WebRTC frame from a pushed native descriptor without copying pixels.
std::optional<webrtc::VideoFrame> c_native_frame_into_webrtc_video_frame(const RTCNativeVideoFrame *frame);

// Releases cached NVIDIA-side views after the owning encoder is destroyed.
void clear_shared_d3d11_texture_cache();

/**
 * A WebRTC frame buffer that holds a GPU surface instead of CPU planes.
 *
 * Neither this class nor Rust ever reads the pixels: the frame is only a carrier
 * for the native handle, which the renderer consumes directly. Because of that,
 * ToI420 deliberately returns null rather than downloading the surface, so a
 * mistake shows up as a failure instead of a silent copy.
 */
class NativeVideoFrameBuffer : public webrtc::VideoFrameBuffer
{
  public:
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> Create(int width, int height);
    static webrtc::scoped_refptr<NativeVideoFrameBuffer> CreateD3D11(const RTCNativeVideoFrame *frame);

    // Releases the handle reference taken by set_native_handle.
    ~NativeVideoFrameBuffer() override;

    Type type() const override;

    int width() const override;

    int height() const override;

    webrtc::scoped_refptr<webrtc::I420BufferInterface> ToI420() override;

    webrtc::scoped_refptr<VideoFrameBuffer> GetMappedFrameBuffer(std::span<Type> types) override;

    std::string storage_representation() const override;

    // The decoded surface. set_native_handle takes a reference that the
    // destructor releases.
    RTCNativeVideoHandle *native_handle() const;

    void set_native_handle(RTCNativeVideoHandle *handle);

    bool is_d3d11() const;

    ID3D11Device *d3d11_device() const;

    ID3D11Texture2D *d3d11_texture() const;

    uint32_t d3d11_array_index() const;

    uint32_t d3d11_format() const;

    D3D11FrameLease *take_frame_lease();

    NativeVideoFrameBuffer(int width, int height);

  private:
    void ReleaseD3D11();

    int _width;
    int _height;
    RTCNativeVideoHandle *_handle = nullptr;
    ID3D11Device *_d3d11_device = nullptr;
    D3D11FrameLease *_lease = nullptr;
    uint32_t _d3d11_array_index = 0;
    uint32_t _d3d11_format = 0;
    void (*_release)(void *) = nullptr;
    void *_release_context = nullptr;
};

#endif // LIBRTC_FRAME_H
