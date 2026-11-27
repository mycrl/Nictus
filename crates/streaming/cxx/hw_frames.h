//
//  hw_frames.h
//  rtc
//
//  Hardware decode surfaces. NVDEC produces CUDA device pointers, which librtc
//  hands to Rust as opaque handles so the renderer can draw them directly.
//
//  Encoding is separate: GeForce cards do not expose D3D11 textures to NVENC, so
//  captured D3D11 frames have to reach CUDA through the interop API before an
//  encoder can consume them. That path lives in the encoder, not here.
//

#ifndef LIBRTC_HW_FRAMES_H
#define LIBRTC_HW_FRAMES_H

#include "rtc.h"

extern "C"
{
#include <libavutil/buffer.h>
#include <libavutil/hwcontext.h>
}

#include <cstdint>

namespace librtc
{

/**
 * Owns one FFmpeg hardware device context.
 *
 * The context is created lazily on first use and reused for every decoder in
 * this process, because creating a CUDA context is expensive and FFmpeg expects
 * one per device.
 */
class HardwareDevice
{
  public:
    HardwareDevice() = default;
    ~HardwareDevice();

    HardwareDevice(const HardwareDevice &) = delete;
    HardwareDevice &operator=(const HardwareDevice &) = delete;

    // Returns a borrowed reference to the device context, creating it on first
    // call. Returns nullptr when the backend is unavailable, for example on a
    // machine without an NVIDIA driver.
    AVBufferRef *Get(AVHWDeviceType type);

    // Returns the CUDA device pointer type, for example AV_HWDEVICE_TYPE_CUDA.
    AVHWDeviceType type() const
    {
        return _type;
    }

  private:
    AVBufferRef *_device = nullptr;
    AVHWDeviceType _type = AV_HWDEVICE_TYPE_NONE;
};

/**
 * Wraps one decoded hardware surface as the handle Rust receives.
 *
 * `frame` is the decoded AVFrame. Its buffer reference is taken over by the
 * handle, so the caller must not unref it. Returns nullptr for software frames
 * or unsupported formats.
 */
RTCNativeVideoHandle *CreateNativeHandleFromFrame(const AVFrame *frame);

} // namespace librtc

#endif // LIBRTC_HW_FRAMES_H
