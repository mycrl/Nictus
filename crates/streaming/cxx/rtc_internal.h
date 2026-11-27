//
//  rtc_internal.h
//  rtc
//
//  Internal C++ definitions for handles exposed as C-compatible types.
//

#ifndef LIBRTC_RTC_INTERNAL_H
#define LIBRTC_RTC_INTERNAL_H
#pragma once

#include "api/peer_connection_interface.h"
#include "rtc.h"

#include <atomic>
#include <memory>
#include <optional>

class PeerConnectionResources;

// A decoded native frame owned by librtc. Rust only ever holds the pointer; the
// layout stays internal so no binding can depend on it.
struct RTCNativeVideoHandle
{
    // Storage kind of the decoded surface.
    RTCNativeFrameKind kind = RTCNativeFrameKindNone;

    // Device that owns the surfaces: a CUcontext or an ID3D11Device.
    void *device = nullptr;

    // Per-plane device pointers. CUDA uses one per plane, D3D11 uses only the
    // first and relies on the texture's own layout.
    void *objects[4] = {};

    // Bytes from one row to the next in each plane.
    int32_t strides[4] = {};

    // Number of valid entries in `objects` and `strides`.
    uint32_t plane_count = 0;

    // Texture array slice, or zero for non-array surfaces.
    uint32_t array_index = 0;

    // AVPixelFormat for CUDA surfaces, DXGI_FORMAT for D3D11 ones.
    uint32_t format = 0;

    uint32_t width = 0;
    uint32_t height = 0;

    // Backing resource the surfaces belong to, such as the decoded AVFrame.
    // Released through `release_owner` when the last reference drops.
    void *owner = nullptr;
    void (*release_owner)(void *owner) = nullptr;

    // References taken through the C ABI plus the decoder's own.
    std::atomic<int> references{1};
};

struct RTCPeerConnection
{
    std::shared_ptr<PeerConnectionResources> resources;
};

struct MediaStreamTrackSender
{
    std::optional<webrtc::scoped_refptr<webrtc::RtpSenderInterface>> value;
};

inline void rtc_error_callback(TrackAddCallback callback, RTCTrackAddError error, void *ctx)
{
    callback(error, ctx);
}

inline void rtc_error_callback(TrackRemoveCallback callback, RTCTrackRemoveError error, void *ctx)
{
    callback(error, ctx);
}

inline void rtc_error_callback(TrackSinkCallback callback, RTCTrackSinkError error, void *ctx)
{
    callback(error, ctx);
}

inline void rtc_error_callback(AddIceCandidateCallback callback, RTCAddIceCandidateError error, void *ctx)
{
    callback(error, ctx);
}

inline void rtc_error_callback(CreateDescCallback callback, RTCCreateDescriptionError error, void *ctx)
{
    callback(error, nullptr, ctx);
}

inline void rtc_error_callback(SetDescCallback callback, RTCSetDescriptionError error, void *ctx)
{
    callback(error, ctx);
}

inline void rtc_error_callback(DataChannelCallback callback, RTCDataChannelCreateError error, void *ctx)
{
    callback(error, nullptr, ctx);
}

inline RTCPeerConnection *rtc_peer_connection(void *handle)
{
    return static_cast<RTCPeerConnection *>(handle);
}

inline MediaStreamTrackSender *media_stream_track_sender(MediaStreamTrack *track)
{
    return track ? static_cast<MediaStreamTrackSender *>(track->sender) : nullptr;
}

inline MediaStreamTrackSender *ensure_media_stream_track_sender(MediaStreamTrack *track)
{
    if (!track)
    {
        return nullptr;
    }

    auto *sender = media_stream_track_sender(track);
    if (!sender)
    {
        sender = new MediaStreamTrackSender{};
        track->sender = sender;
    }

    return sender;
}

#endif // LIBRTC_RTC_INTERNAL_H
