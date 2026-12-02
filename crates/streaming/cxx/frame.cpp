//
//  frame.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "frame.h"

#include "api/video/i420_buffer.h"
#include "rtc_base/ref_counted_object.h"

#include <string>

namespace
{
void fill_i420(const webrtc::I420BufferInterface *buffer, IVideoFrame *frame)
{
    frame->buffer_type = RTCVideoFrameBufferTypeI420;
    frame->plane_count = 3;
    frame->planes[0] = buffer->DataY();
    frame->planes[1] = buffer->DataU();
    frame->planes[2] = buffer->DataV();
    frame->strides[0] = buffer->StrideY();
    frame->strides[1] = buffer->StrideU();
    frame->strides[2] = buffer->StrideV();
}

std::optional<webrtc::VideoFrame> make_video_frame(const webrtc::scoped_refptr<webrtc::VideoFrameBuffer> &buffer,
                                                   const IVideoFrame &frame)
{
    if (!buffer)
    {
        return std::nullopt;
    }

    // Only the relative capture time is set. An NTP timestamp has to be absolute
    // wall-clock milliseconds; feeding a relative value makes WebRTC classify
    // every frame as stale and drop it before it reaches the encoder.
    return webrtc::VideoFrame::Builder()
        .set_video_frame_buffer(buffer)
        .set_rotation(webrtc::kVideoRotation_0)
        .set_timestamp_us(frame.timestamp)
        .set_rtp_timestamp(frame.rtp_timestamp)
        .build();
}
} // namespace

webrtc::scoped_refptr<NativeVideoFrameBuffer> NativeVideoFrameBuffer::Create(int width, int height)
{
    if (width <= 0 || height <= 0)
    {
        return nullptr;
    }

    auto *buffer = new webrtc::RefCountedObject<NativeVideoFrameBuffer>(width, height);
    buffer->AddRef();
    return webrtc::scoped_refptr<NativeVideoFrameBuffer>(buffer);
}

NativeVideoFrameBuffer::NativeVideoFrameBuffer(int width, int height) : _width(width), _height(height)
{
}

NativeVideoFrameBuffer::~NativeVideoFrameBuffer()
{
    ReleaseTextureOwner();
}

webrtc::scoped_refptr<NativeVideoFrameBuffer> NativeVideoFrameBuffer::CreateNative(const RTCNativeVideoFrame *frame)
{
    if (!frame || frame->kind != RTCNativeFrameKindD3D11Texture || !frame->texture_owner.context ||
        !frame->texture_owner.release)
    {
        return nullptr;
    }

    auto buffer = Create(static_cast<int>(frame->width), static_cast<int>(frame->height));
    if (!buffer)
    {
        return nullptr;
    }

    buffer->_texture_owner = frame->texture_owner;
    buffer->_texture_array_index = frame->array_index;
    buffer->_texture_format = frame->format;
    return buffer;
}

webrtc::VideoFrameBuffer::Type NativeVideoFrameBuffer::type() const
{
    return Type::kNative;
}

int NativeVideoFrameBuffer::width() const
{
    return _width;
}

int NativeVideoFrameBuffer::height() const
{
    return _height;
}

webrtc::scoped_refptr<webrtc::I420BufferInterface> NativeVideoFrameBuffer::ToI420()
{
    return nullptr;
}

webrtc::scoped_refptr<webrtc::VideoFrameBuffer> NativeVideoFrameBuffer::GetMappedFrameBuffer(std::span<Type> types)
{
    (void)types;
    return nullptr;
}

std::string NativeVideoFrameBuffer::storage_representation() const
{
    return "native";
}

bool NativeVideoFrameBuffer::has_texture_owner() const
{
    return _texture_owner.context && _texture_owner.release;
}

uint32_t NativeVideoFrameBuffer::texture_array_index() const
{
    return _texture_array_index;
}

uint32_t NativeVideoFrameBuffer::texture_format() const
{
    return _texture_format;
}

RTCVideoFrameOwner NativeVideoFrameBuffer::take_texture_owner()
{
    auto owner = _texture_owner;
    _texture_owner = {};
    return owner;
}

void NativeVideoFrameBuffer::ReleaseTextureOwner()
{
    if (_texture_owner.context && _texture_owner.release)
    {
        _texture_owner.release(_texture_owner.context);
        _texture_owner = {};
    }
}

void rtc_free_video_frame(IVideoFrame *frame)
{
    release_native_frame_owner(frame);
    delete frame;
}

void release_native_frame_owner(IVideoFrame *frame)
{
    if (frame && frame->buffer_type == RTCVideoFrameBufferTypeNative && frame->native_frame.texture_owner.release)
    {
        frame->native_frame.texture_owner.release(frame->native_frame.texture_owner.context);
        frame->native_frame.texture_owner = {};
    }
}

bool webrtc_video_frame_into_c_video_frame(const webrtc::VideoFrame &video_frame,
                                           IVideoFrame *out,
                                           webrtc::scoped_refptr<webrtc::VideoFrameBuffer> *holder)
{
    if (!out || !holder || !video_frame.video_frame_buffer())
    {
        return false;
    }

    *out = {};
    out->width = video_frame.width();
    out->height = video_frame.height();
    out->timestamp = video_frame.timestamp_us();
    out->rtp_timestamp = video_frame.rtp_timestamp();

    auto buffer = video_frame.video_frame_buffer();
    *holder = buffer;

    if (buffer->type() == webrtc::VideoFrameBuffer::Type::kNative)
    {
        if (auto *native = dynamic_cast<NativeVideoFrameBuffer *>(buffer.get()))
        {
            if (!native->has_texture_owner())
            {
                return false;
            }

            out->buffer_type = RTCVideoFrameBufferTypeNative;
            out->native_frame.kind = RTCNativeFrameKindD3D11Texture;
            out->native_frame.array_index = native->texture_array_index();
            out->native_frame.format = native->texture_format();
            out->native_frame.width = out->width;
            out->native_frame.height = out->height;
            out->native_frame.timestamp_us = out->timestamp;
            out->native_frame.rtp_timestamp = out->rtp_timestamp;
            out->native_frame.texture_owner = native->take_texture_owner();
            return true;
        }
    }

    auto i420 = buffer->ToI420();
    if (!i420)
    {
        return false;
    }

    *holder = i420;
    fill_i420(i420.get(), out);
    return true;
}

std::optional<webrtc::VideoFrame> c_video_frame_into_webrtc_video_frame(IVideoFrame *frame)
{
    if (!frame || frame->width == 0 || frame->height == 0)
    {
        return std::nullopt;
    }

    if (frame->buffer_type == RTCVideoFrameBufferTypeNative)
    {
        auto buffer = NativeVideoFrameBuffer::CreateNative(&frame->native_frame);
        if (!buffer)
        {
            return std::nullopt;
        }

        frame->native_frame.texture_owner = {};
        return make_video_frame(buffer, *frame);
    }

    if (frame->buffer_type != RTCVideoFrameBufferTypeI420 || frame->plane_count < 3 || !frame->planes[0] ||
        !frame->planes[1] || !frame->planes[2])
    {
        return std::nullopt;
    }

    const uint32_t chroma_width = (frame->width + 1) / 2;
    if (frame->strides[0] < frame->width || frame->strides[1] < chroma_width || frame->strides[2] < chroma_width)
    {
        return std::nullopt;
    }

    auto buffer = webrtc::I420Buffer::Copy(frame->width,
                                           frame->height,
                                           frame->planes[0],
                                           frame->strides[0],
                                           frame->planes[1],
                                           frame->strides[1],
                                           frame->planes[2],
                                           frame->strides[2]);
    return make_video_frame(buffer, *frame);
}

IAudioFrame *pcm_into_c_audio_frame(const int16_t *data,
                                    int sample_rate,
                                    size_t channels,
                                    size_t frames,
                                    int64_t timestamp)
{
    assert(data);

    IAudioFrame *frame = new IAudioFrame{};

    frame->data = data;
    frame->frames = frames;
    frame->channels = channels;
    frame->size = frames * channels * sizeof(int16_t);
    frame->timestamp = timestamp;
    frame->sample_rate = sample_rate;

    return frame;
}
