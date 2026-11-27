//
//  media_stream_track.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_MEDIA_STREAM_TRACK_H
#define LIBRTC_MEDIA_STREAM_TRACK_H
#pragma once

#include "audio_track.h"
#include "base.h"
#include "rtc.h"
#include "rtc_internal.h"
#include "video_track.h"

struct RTCTrackSinkRegistration
{
    MediaStreamTrackKind kind;
    void *sink;
    void (*destroy)(void *ctx);
    void *ctx;
};

MediaStreamTrack *webrtc_video_track_into_media_stream_track(webrtc::VideoTrackInterface *track,
                                                             std::shared_ptr<PeerConnectionResources> resources);
MediaStreamTrack *webrtc_audio_track_into_media_stream_track(webrtc::AudioTrackInterface *track,
                                                             std::shared_ptr<PeerConnectionResources> resources);

#endif // LIBRTC_MEDIA_STREAM_TRACK_H
