//
//  frame.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "frame.h"

#include "api/video/i010_buffer.h"
#include "api/video/i210_buffer.h"
#include "api/video/i410_buffer.h"
#include "api/video/i420_buffer.h"
#include "api/video/i422_buffer.h"
#include "api/video/i444_buffer.h"
#include "api/video/nv12_buffer.h"
#include "rtc_base/ref_counted_object.h"
#include "rtc_base/time_utils.h"

#include <algorithm>
#include <cstring>
#include <d3d11_1.h>
#include <dxgi1_2.h>
#include <memory>
#include <mutex>
#include <span>
#include <string>
#include <unordered_map>
#include <vector>

D3D11FrameLease::D3D11FrameLease(ID3D11Texture2D *texture,
                                 IDXGIKeyedMutex *mutex,
                                 void (*release)(void *),
                                 void *release_context)
    : _texture(texture), _mutex(mutex), _release(release), _release_context(release_context)
{
}

D3D11FrameLease::~D3D11FrameLease()
{
    if (_mutex)
    {
        _mutex->ReleaseSync(0);
        _mutex->Release();
        _mutex = nullptr;
    }

    if (_texture)
    {
        _texture->Release();
        _texture = nullptr;
    }

    if (_release)
    {
        _release(_release_context);
        _release = nullptr;
        _release_context = nullptr;
    }
}

void D3D11FrameLease::AddRef()
{
    _references.fetch_add(1, std::memory_order_relaxed);
}

void D3D11FrameLease::Release()
{
    if (_references.fetch_sub(1, std::memory_order_acq_rel) == 1)
    {
        delete this;
    }
}

ID3D11Texture2D *D3D11FrameLease::texture() const
{
    return _texture;
}

namespace
{
ID3D11Device *nvidia_device()
{
    static std::once_flag initialized;
    static ID3D11Device *device = nullptr;

    std::call_once(initialized,
                   []()
                   {
                       IDXGIFactory1 *factory = nullptr;
                       if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))))
                       {
                           return;
                       }

                       for (UINT index = 0;; ++index)
                       {
                           IDXGIAdapter1 *adapter = nullptr;
                           if (factory->EnumAdapters1(index, &adapter) == DXGI_ERROR_NOT_FOUND)
                           {
                               break;
                           }

                           DXGI_ADAPTER_DESC1 desc{};
                           if (SUCCEEDED(adapter->GetDesc1(&desc)) && desc.VendorId == 0x10DE)
                           {
                               const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_0};
                               D3D11CreateDevice(adapter,
                                                 D3D_DRIVER_TYPE_UNKNOWN,
                                                 nullptr,
                                                 D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                                                 levels,
                                                 ARRAYSIZE(levels),
                                                 D3D11_SDK_VERSION,
                                                 &device,
                                                 nullptr,
                                                 nullptr);
                           }

                           adapter->Release();
                           if (device)
                           {
                               break;
                           }
                       }

                       factory->Release();
                   });

    if (device)
    {
        device->AddRef();
    }

    return device;
}

struct SharedD3D11Texture
{
    ID3D11Texture2D *producer = nullptr;
    ID3D11Device *device = nullptr;
    ID3D11Texture2D *texture = nullptr;
    IDXGIKeyedMutex *keyed_mutex = nullptr;

    ~SharedD3D11Texture()
    {
        if (keyed_mutex)
        {
            keyed_mutex->Release();
        }

        if (texture)
        {
            texture->Release();
        }

        if (device)
        {
            device->Release();
        }

        if (producer)
        {
            producer->Release();
        }
    }
};

std::mutex shared_textures_mutex;
std::unordered_map<ID3D11Texture2D *, std::unique_ptr<SharedD3D11Texture>> shared_textures;

bool open_shared_d3d11_texture_uncached(ID3D11Texture2D *producer,
                                        ID3D11Device **device,
                                        ID3D11Texture2D **texture,
                                        IDXGIKeyedMutex **keyed_mutex)
{
    IDXGIResource1 *resource = nullptr;
    if (FAILED(producer->QueryInterface(IID_PPV_ARGS(&resource))))
    {
        return false;
    }

    HANDLE handle = nullptr;
    const HRESULT handle_result =
        resource->CreateSharedHandle(nullptr, DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE, nullptr, &handle);
    resource->Release();
    if (FAILED(handle_result))
    {
        fprintf(stderr, "[librtc] CreateSharedHandle failed: 0x%08lx\n", handle_result);
        return false;
    }

    ID3D11Device *consumer_device = nvidia_device();
    ID3D11Device1 *device1 = nullptr;
    if (!consumer_device || FAILED(consumer_device->QueryInterface(IID_PPV_ARGS(&device1))))
    {
        fprintf(stderr, "[librtc] NVIDIA ID3D11Device1 unavailable\n");
        CloseHandle(handle);
        if (consumer_device)
        {
            consumer_device->Release();
        }
        return false;
    }

    const HRESULT open_result = device1->OpenSharedResource1(handle, IID_PPV_ARGS(texture));
    device1->Release();
    CloseHandle(handle);
    if (FAILED(open_result))
    {
        fprintf(stderr, "[librtc] OpenSharedResource1 failed: 0x%08lx\n", open_result);
        consumer_device->Release();
        return false;
    }

    const HRESULT mutex_result = (*texture)->QueryInterface(IID_PPV_ARGS(keyed_mutex));
    if (FAILED(mutex_result))
    {
        fprintf(stderr, "[librtc] shared keyed mutex unavailable: 0x%08lx\n", mutex_result);
        (*texture)->Release();
        *texture = nullptr;
        consumer_device->Release();
        return false;
    }

    *device = consumer_device;
    return true;
}

bool open_shared_d3d11_texture(ID3D11Texture2D *producer,
                               ID3D11Device **device,
                               ID3D11Texture2D **texture,
                               IDXGIKeyedMutex **keyed_mutex)
{
    std::lock_guard lock(shared_textures_mutex);
    auto entry = shared_textures.find(producer);
    if (entry == shared_textures.end())
    {
        auto shared = std::make_unique<SharedD3D11Texture>();
        if (!open_shared_d3d11_texture_uncached(producer, &shared->device, &shared->texture, &shared->keyed_mutex))
        {
            return false;
        }

        // Keeping the producer alive prevents its COM address from being reused
        // while NVENC's registered-resource cache is keyed by this pointer.
        producer->AddRef();
        shared->producer = producer;
        entry = shared_textures.emplace(producer, std::move(shared)).first;
    }

    entry->second->device->AddRef();
    entry->second->texture->AddRef();
    entry->second->keyed_mutex->AddRef();
    *device = entry->second->device;
    *texture = entry->second->texture;
    *keyed_mutex = entry->second->keyed_mutex;
    return true;
}

void discard_shared_d3d11_texture(ID3D11Texture2D *producer)
{
    std::lock_guard lock(shared_textures_mutex);
    shared_textures.erase(producer);
}

uint32_t half_extent(uint32_t value)
{
    return (value + 1) / 2;
}

bool valid_plane(const uint8_t *plane, uint32_t stride, uint32_t minimum_width, uint32_t rows)
{
    return plane && stride >= minimum_width && rows != 0;
}

void copy_plane_8(const uint8_t *source,
                  uint32_t source_stride,
                  uint8_t *destination,
                  int destination_stride,
                  uint32_t width,
                  uint32_t rows)
{
    for (uint32_t row = 0; row < rows; ++row)
    {
        std::memcpy(destination + row * destination_stride, source + row * source_stride, width);
    }
}

void copy_plane_16(const uint8_t *source,
                   uint32_t source_stride,
                   uint16_t *destination,
                   int destination_stride,
                   uint32_t width,
                   uint32_t rows)
{
    for (uint32_t row = 0; row < rows; ++row)
    {
        std::memcpy(destination + row * destination_stride, source + row * source_stride, width * sizeof(uint16_t));
    }
}

class I420ABufferCopy : public webrtc::I420ABufferInterface
{
  public:
    static webrtc::scoped_refptr<I420ABufferCopy> Create(const IVideoFrame &frame)
    {
        auto *buffer = new webrtc::RefCountedObject<I420ABufferCopy>(frame);
        buffer->AddRef();
        return webrtc::scoped_refptr<I420ABufferCopy>(buffer);
    }

    int width() const override
    {
        return _yuv->width();
    }

    int height() const override
    {
        return _yuv->height();
    }

    const uint8_t *DataY() const override
    {
        return _yuv->DataY();
    }

    const uint8_t *DataU() const override
    {
        return _yuv->DataU();
    }

    const uint8_t *DataV() const override
    {
        return _yuv->DataV();
    }

    int StrideY() const override
    {
        return _yuv->StrideY();
    }

    int StrideU() const override
    {
        return _yuv->StrideU();
    }

    int StrideV() const override
    {
        return _yuv->StrideV();
    }

    const uint8_t *DataA() const override
    {
        return _alpha.data();
    }

    int StrideA() const override
    {
        return static_cast<int>(_alpha_stride);
    }

    explicit I420ABufferCopy(const IVideoFrame &frame)
        : _yuv(webrtc::I420Buffer::Copy(frame.width,
                                        frame.height,
                                        frame.planes[0],
                                        frame.strides[0],
                                        frame.planes[1],
                                        frame.strides[1],
                                        frame.planes[2],
                                        frame.strides[2]))
        , _alpha_stride(frame.strides[3])
        , _alpha(static_cast<size_t>(_alpha_stride) * frame.height)
    {
        copy_plane_8(frame.planes[3], frame.strides[3], _alpha.data(), StrideA(), frame.width, frame.height);
    }

    ~I420ABufferCopy() override = default;

  private:
    webrtc::scoped_refptr<webrtc::I420Buffer> _yuv;
    uint32_t _alpha_stride;
    std::vector<uint8_t> _alpha;
};

void fill_planar_8(const webrtc::PlanarYuv8Buffer *buffer, RTCVideoFrameBufferType type, IVideoFrame *frame)
{
    frame->buffer_type = type;
    frame->plane_count = 3;
    frame->planes[0] = buffer->DataY();
    frame->planes[1] = buffer->DataU();
    frame->planes[2] = buffer->DataV();
    frame->strides[0] = buffer->StrideY();
    frame->strides[1] = buffer->StrideU();
    frame->strides[2] = buffer->StrideV();
}

void fill_planar_16(const webrtc::PlanarYuv16BBuffer *buffer, RTCVideoFrameBufferType type, IVideoFrame *frame)
{
    frame->buffer_type = type;
    frame->plane_count = 3;
    frame->planes[0] = reinterpret_cast<const uint8_t *>(buffer->DataY());
    frame->planes[1] = reinterpret_cast<const uint8_t *>(buffer->DataU());
    frame->planes[2] = reinterpret_cast<const uint8_t *>(buffer->DataV());
    frame->strides[0] = buffer->StrideY() * sizeof(uint16_t);
    frame->strides[1] = buffer->StrideU() * sizeof(uint16_t);
    frame->strides[2] = buffer->StrideV() * sizeof(uint16_t);
}

template <typename Buffer>
bool copy_16_planes(webrtc::scoped_refptr<Buffer> buffer,
                    const IVideoFrame &frame,
                    uint32_t chroma_width,
                    uint32_t chroma_height)
{
    if (!buffer)
    {
        return false;
    }

    copy_plane_16(
        frame.planes[0], frame.strides[0], buffer->MutableDataY(), buffer->StrideY(), frame.width, frame.height);
    copy_plane_16(
        frame.planes[1], frame.strides[1], buffer->MutableDataU(), buffer->StrideU(), chroma_width, chroma_height);
    copy_plane_16(
        frame.planes[2], frame.strides[2], buffer->MutableDataV(), buffer->StrideV(), chroma_width, chroma_height);
    return true;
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
    if (_handle)
    {
        rtc_free_native_video_frame(_handle);
        _handle = nullptr;
    }

    ReleaseD3D11();
}

webrtc::scoped_refptr<NativeVideoFrameBuffer> NativeVideoFrameBuffer::CreateD3D11(const RTCNativeVideoFrame *frame)
{
    if (!frame || !frame->device || !frame->object || frame->kind != RTCNativeFrameKindD3D11Texture)
    {
        return nullptr;
    }

    auto buffer = Create(static_cast<int>(frame->width), static_cast<int>(frame->height));
    if (!buffer)
    {
        return nullptr;
    }

    auto *producer_device = static_cast<ID3D11Device *>(reinterpret_cast<IUnknown *>(frame->device));
    auto *producer_texture = static_cast<ID3D11Texture2D *>(reinterpret_cast<IUnknown *>(frame->object));
    D3D11_TEXTURE2D_DESC desc{};
    producer_texture->GetDesc(&desc);
    ID3D11Device *consumer_device = nullptr;
    ID3D11Texture2D *consumer_texture = nullptr;
    IDXGIKeyedMutex *keyed_mutex = nullptr;
    if (desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_NTHANDLE)
    {
        if (!open_shared_d3d11_texture(producer_texture, &consumer_device, &consumer_texture, &keyed_mutex))
        {
            return nullptr;
        }

        const HRESULT acquire_result = keyed_mutex->AcquireSync(1, INFINITE);
        if (FAILED(acquire_result))
        {
            fprintf(stderr, "[librtc] shared keyed mutex acquire failed: 0x%08lx\n", acquire_result);
            discard_shared_d3d11_texture(producer_texture);
            keyed_mutex->Release();
            consumer_texture->Release();
            consumer_device->Release();
            return nullptr;
        }
    }
    else
    {
        consumer_device = producer_device;
        consumer_texture = producer_texture;
        consumer_device->AddRef();
        consumer_texture->AddRef();
    }
    buffer->_d3d11_device = consumer_device;
    buffer->_lease = new D3D11FrameLease(consumer_texture, keyed_mutex, frame->release, frame->release_ctx);
    buffer->_d3d11_array_index = frame->array_index;
    buffer->_d3d11_format = frame->format;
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

RTCNativeVideoHandle *NativeVideoFrameBuffer::native_handle() const
{
    return _handle;
}

void NativeVideoFrameBuffer::set_native_handle(RTCNativeVideoHandle *handle)
{
    _handle = handle;
}

bool NativeVideoFrameBuffer::is_d3d11() const
{
    return _d3d11_device && _lease;
}

ID3D11Device *NativeVideoFrameBuffer::d3d11_device() const
{
    return _d3d11_device;
}

ID3D11Texture2D *NativeVideoFrameBuffer::d3d11_texture() const
{
    return _lease ? _lease->texture() : nullptr;
}

uint32_t NativeVideoFrameBuffer::d3d11_array_index() const
{
    return _d3d11_array_index;
}

uint32_t NativeVideoFrameBuffer::d3d11_format() const
{
    return _d3d11_format;
}

D3D11FrameLease *NativeVideoFrameBuffer::take_frame_lease()
{
    auto *lease = _lease;
    _lease = nullptr;
    return lease;
}

void NativeVideoFrameBuffer::ReleaseD3D11()
{
    if (_lease)
    {
        _lease->Release();
        _lease = nullptr;
    }

    if (_d3d11_device)
    {
        _d3d11_device->Release();
        _d3d11_device = nullptr;
    }
}

void clear_shared_d3d11_texture_cache()
{
    std::lock_guard lock(shared_textures_mutex);
    shared_textures.clear();
}

void rtc_free_video_frame(IVideoFrame *frame)
{
    delete frame;
}

void rtc_free_audio_frame(IAudioFrame *frame)
{
    delete frame;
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

    switch (buffer->type())
    {
    case webrtc::VideoFrameBuffer::Type::kNative:
        if (auto *native = dynamic_cast<NativeVideoFrameBuffer *>(buffer.get()))
        {
            out->buffer_type = RTCVideoFrameBufferTypeNative;
            out->native_handle = native->native_handle();
            return true;
        }
        else
        {
            auto i420 = buffer->ToI420();
            if (!i420)
            {
                return false;
            }

            *holder = i420;
            fill_planar_8(i420.get(), RTCVideoFrameBufferTypeI420, out);
            return true;
        }
    case webrtc::VideoFrameBuffer::Type::kI420:
        fill_planar_8(buffer->GetI420(), RTCVideoFrameBufferTypeI420, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kI420A: {
        auto *i420a = buffer->GetI420A();
        fill_planar_8(i420a, RTCVideoFrameBufferTypeI420A, out);
        out->plane_count = 4;
        out->planes[3] = i420a->DataA();
        out->strides[3] = i420a->StrideA();
        return true;
    }
    case webrtc::VideoFrameBuffer::Type::kI422:
        fill_planar_8(buffer->GetI422(), RTCVideoFrameBufferTypeI422, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kI444:
        fill_planar_8(buffer->GetI444(), RTCVideoFrameBufferTypeI444, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kI010:
        fill_planar_16(buffer->GetI010(), RTCVideoFrameBufferTypeI010, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kI210:
        fill_planar_16(buffer->GetI210(), RTCVideoFrameBufferTypeI210, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kI410:
        fill_planar_16(buffer->GetI410(), RTCVideoFrameBufferTypeI410, out);
        return true;
    case webrtc::VideoFrameBuffer::Type::kNV12: {
        auto *nv12 = buffer->GetNV12();
        out->buffer_type = RTCVideoFrameBufferTypeNV12;
        out->plane_count = 2;
        out->planes[0] = nv12->DataY();
        out->planes[1] = nv12->DataUV();
        out->strides[0] = nv12->StrideY();
        out->strides[1] = nv12->StrideUV();
        return true;
    }
    }

    return false;
}

std::optional<webrtc::VideoFrame> c_video_frame_into_webrtc_video_frame(const IVideoFrame *frame)
{
    if (!frame || frame->width == 0 || frame->height == 0)
    {
        return std::nullopt;
    }

    if (frame->buffer_type == RTCVideoFrameBufferTypeNative)
    {
        if (!frame->native_handle)
        {
            return std::nullopt;
        }

        // A decoded native frame already lives in a WebRTC buffer, so rebuild
        // the wrapper that carries the handle rather than round-tripping pixels.
        auto buffer = NativeVideoFrameBuffer::Create(frame->width, frame->height);
        if (!buffer)
        {
            return std::nullopt;
        }

        buffer->set_native_handle(frame->native_handle);
        return make_video_frame(buffer, *frame);
    }

    uint32_t expected_planes = 0;
    bool is_16_bit = false;
    switch (frame->buffer_type)
    {
    case RTCVideoFrameBufferTypeI420:
        expected_planes = 3;
        break;
    case RTCVideoFrameBufferTypeI420A:
        expected_planes = 4;
        break;
    case RTCVideoFrameBufferTypeI422:
    case RTCVideoFrameBufferTypeI444:
        expected_planes = 3;
        break;
    case RTCVideoFrameBufferTypeI010:
    case RTCVideoFrameBufferTypeI210:
    case RTCVideoFrameBufferTypeI410:
        expected_planes = 3;
        is_16_bit = true;
        break;
    case RTCVideoFrameBufferTypeNV12:
        expected_planes = 2;
        break;
    case RTCVideoFrameBufferTypeNative:
        return std::nullopt;
    }

    if (frame->plane_count != expected_planes)
    {
        return std::nullopt;
    }

    for (uint32_t plane = 0; plane < frame->plane_count; ++plane)
    {
        uint32_t minimum_width = frame->width;
        uint32_t rows = frame->height;

        if (frame->buffer_type == RTCVideoFrameBufferTypeI420 || frame->buffer_type == RTCVideoFrameBufferTypeI420A ||
            frame->buffer_type == RTCVideoFrameBufferTypeI010)
        {
            if (plane > 0)
            {
                minimum_width = half_extent(frame->width);
                rows = half_extent(frame->height);
            }
        }
        else if (frame->buffer_type == RTCVideoFrameBufferTypeI422 || frame->buffer_type == RTCVideoFrameBufferTypeI210)
        {
            if (plane > 0)
            {
                minimum_width = half_extent(frame->width);
            }
        }
        else if (frame->buffer_type == RTCVideoFrameBufferTypeNV12 && plane == 1)
        {
            minimum_width = frame->width;
            rows = half_extent(frame->height);
        }

        if (frame->buffer_type == RTCVideoFrameBufferTypeI420A && plane == 3)
        {
            minimum_width = frame->width;
            rows = frame->height;
        }

        uint32_t minimum_stride = minimum_width * (is_16_bit ? sizeof(uint16_t) : 1);
        if (!valid_plane(frame->planes[plane], frame->strides[plane], minimum_stride, rows))
        {
            return std::nullopt;
        }
    }

    webrtc::scoped_refptr<webrtc::VideoFrameBuffer> buffer;
    switch (frame->buffer_type)
    {
    case RTCVideoFrameBufferTypeNative:
        return std::nullopt;
    case RTCVideoFrameBufferTypeI420:
        buffer = webrtc::I420Buffer::Copy(frame->width,
                                          frame->height,
                                          frame->planes[0],
                                          frame->strides[0],
                                          frame->planes[1],
                                          frame->strides[1],
                                          frame->planes[2],
                                          frame->strides[2]);
        break;
    case RTCVideoFrameBufferTypeI420A:
        buffer = I420ABufferCopy::Create(*frame);
        break;
    case RTCVideoFrameBufferTypeI422:
        buffer = webrtc::I422Buffer::Copy(frame->width,
                                          frame->height,
                                          frame->planes[0],
                                          frame->strides[0],
                                          frame->planes[1],
                                          frame->strides[1],
                                          frame->planes[2],
                                          frame->strides[2]);
        break;
    case RTCVideoFrameBufferTypeI444:
        buffer = webrtc::I444Buffer::Copy(frame->width,
                                          frame->height,
                                          frame->planes[0],
                                          frame->strides[0],
                                          frame->planes[1],
                                          frame->strides[1],
                                          frame->planes[2],
                                          frame->strides[2]);
        break;
    case RTCVideoFrameBufferTypeI010: {
        auto output = webrtc::I010Buffer::Create(frame->width, frame->height);
        if (!copy_16_planes(output, *frame, half_extent(frame->width), half_extent(frame->height)))
        {
            return std::nullopt;
        }
        buffer = output;
        break;
    }
    case RTCVideoFrameBufferTypeI210: {
        auto output = webrtc::I210Buffer::Create(frame->width, frame->height);
        if (!copy_16_planes(output, *frame, half_extent(frame->width), frame->height))
        {
            return std::nullopt;
        }
        buffer = output;
        break;
    }
    case RTCVideoFrameBufferTypeI410: {
        auto output = webrtc::I410Buffer::Create(frame->width, frame->height);
        if (!copy_16_planes(output, *frame, frame->width, frame->height))
        {
            return std::nullopt;
        }
        buffer = output;
        break;
    }
    case RTCVideoFrameBufferTypeNV12: {
        auto nv12 = webrtc::NV12Buffer::Create(frame->width, frame->height);
        if (!nv12)
        {
            return std::nullopt;
        }

        copy_plane_8(
            frame->planes[0], frame->strides[0], nv12->MutableDataY(), nv12->StrideY(), frame->width, frame->height);
        copy_plane_8(frame->planes[1],
                     frame->strides[1],
                     nv12->MutableDataUV(),
                     nv12->StrideUV(),
                     frame->width,
                     half_extent(frame->height));
        buffer = nv12;
        break;
    }
    }

    return make_video_frame(buffer, *frame);
}

std::optional<webrtc::VideoFrame> c_native_frame_into_webrtc_video_frame(const RTCNativeVideoFrame *frame)
{
    if (!frame || frame->width == 0 || frame->height == 0 || !frame->object)
    {
        return std::nullopt;
    }

    auto buffer = NativeVideoFrameBuffer::CreateD3D11(frame);
    if (!buffer)
    {
        return std::nullopt;
    }

    IVideoFrame view{};
    view.buffer_type = RTCVideoFrameBufferTypeNative;
    view.width = frame->width;
    view.height = frame->height;
    view.timestamp = frame->timestamp_us;
    view.rtp_timestamp = frame->rtp_timestamp;
    return make_video_frame(buffer, view);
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
