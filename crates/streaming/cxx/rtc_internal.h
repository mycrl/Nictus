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

#include <memory>
#include <optional>

class PeerConnectionResources;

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
