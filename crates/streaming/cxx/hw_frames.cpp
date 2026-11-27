//
//  hw_frames.cpp
//  rtc
//

#include "hw_frames.h"

#include "rtc_internal.h"

extern "C"
{
#include <libavutil/frame.h>
#include <libavutil/pixfmt.h>
}

#include <string>

namespace librtc
{
namespace
{

// Releases the AVFrame that backs a CUDA handle.
void release_av_frame(void *owner)
{
    AVFrame *frame = static_cast<AVFrame *>(owner);
    av_frame_free(&frame);
}

bool is_cuda_format(AVPixelFormat format)
{
    return format == AV_PIX_FMT_CUDA;
}

uint32_t cuda_format_id(AVPixelFormat format)
{
    return static_cast<uint32_t>(format);
}

} // namespace

HardwareDevice::~HardwareDevice()
{
    if (_device)
    {
        av_buffer_unref(&_device);
    }
}

AVBufferRef *HardwareDevice::Get(AVHWDeviceType type)
{
    if (_device && _type == type)
    {
        return _device;
    }

    // Switching backends mid-process is not supported: the decoders that hold
    // the old context would keep it alive anyway.
    if (_device)
    {
        return nullptr;
    }

    if (av_hwdevice_ctx_create(&_device, type, nullptr, nullptr, 0) < 0)
    {
        _device = nullptr;
        return nullptr;
    }

    _type = type;
    return _device;
}

RTCNativeVideoHandle *CreateNativeHandleFromFrame(const AVFrame *frame)
{
    if (!frame || !frame->hw_frames_ctx || frame->width <= 0 || frame->height <= 0)
    {
        return nullptr;
    }

    const auto *frames = reinterpret_cast<const AVHWFramesContext *>(frame->hw_frames_ctx->data);
    if (!frames || !is_cuda_format(frames->format))
    {
        return nullptr;
    }

    auto *handle = new RTCNativeVideoHandle{};
    handle->kind = RTCNativeFrameKindCudaBuffer;
    handle->device = frames->device_ref ? frames->device_ref->data : nullptr;
    handle->format = cuda_format_id(frames->format);
    handle->width = static_cast<uint32_t>(frame->width);
    handle->height = static_cast<uint32_t>(frame->height);

    // CUDA frames expose one device pointer per plane.
    const uint32_t plane_count = frame->format == AV_PIX_FMT_YUV420P ? 3 : 2;
    if (frame->format == AV_PIX_FMT_CUDA || frame->format == AV_PIX_FMT_NV12)
    {
        // AVFrame.data holds CUdeviceptr values for CUDA frames, cast to uint8_t*.
        for (uint32_t plane = 0; plane < plane_count; ++plane)
        {
            handle->objects[plane] = reinterpret_cast<void *>(frame->data[plane]);
            handle->strides[plane] = frame->linesize[plane];
        }
    }
    else
    {
        delete handle;
        return nullptr;
    }

    handle->plane_count = plane_count;

    // Hold the decoded frame open: the CUDA pointers are only valid while it
    // lives.
    AVFrame *owner = av_frame_alloc();
    if (!owner)
    {
        delete handle;
        return nullptr;
    }

    if (av_frame_ref(owner, frame) < 0)
    {
        av_frame_free(&owner);
        delete handle;
        return nullptr;
    }

    handle->owner = owner;
    handle->release_owner = release_av_frame;
    return handle;
}

} // namespace librtc
