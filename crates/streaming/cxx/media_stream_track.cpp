//
//  media_stream_track.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "media_stream_track.h"
#include "api/video/i420_buffer.h"
#include "frame.h"
#include "rtc_internal.h"

#include <cassert>
#include <limits>

namespace
{
template <typename T> void release_ref_counted(void *&ptr)
{
    auto *ref_counted = static_cast<T *>(ptr);
    if (ref_counted)
    {
        ref_counted->Release();
    }

    ptr = nullptr;
}
} // namespace

void rtc_free_media_stream_track(MediaStreamTrack *track)
{
    if (!track)
    {
        return;
    }

    // The sender may belong to an already-closed PeerConnection. Its proxy
    // can no longer dispatch signaling-thread calls, so only release the
    // local reference here. Closing the PeerConnection stops the sender.
    delete static_cast<MediaStreamTrackSender *>(track->sender);
    track->sender = nullptr;

    release_ref_counted<IVideoTrackSink>(track->video_sink);
    release_ref_counted<IAudioTrackSink>(track->audio_sink);
    release_ref_counted<IVideoTrackSource>(track->video_source);
    release_ref_counted<IAudioTrackSource>(track->audio_source);
    free_c_str(track->label);
    free_ptr(track);
}

MediaStreamTrack *webrtc_video_track_into_media_stream_track(webrtc::VideoTrackInterface *itrack,
                                                             std::shared_ptr<PeerConnectionResources> resources)
{
    if (!itrack)
    {
        return nullptr;
    }

    MediaStreamTrack *track = new MediaStreamTrack{};
    track->video_sink =
        IVideoTrackSink::Create(webrtc::scoped_refptr<webrtc::VideoTrackInterface>(itrack), std::move(resources));
    if (!track->video_sink)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    auto id = itrack->id();
    track->label = copy_c_str(id);
    if (!track->label)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->kind = MediaStreamTrackKindVideo;
    return track;
}

MediaStreamTrack *webrtc_audio_track_into_media_stream_track(webrtc::AudioTrackInterface *itrack,
                                                             std::shared_ptr<PeerConnectionResources> resources)
{
    if (!itrack)
    {
        return nullptr;
    }

    MediaStreamTrack *track = new MediaStreamTrack{};
    track->audio_sink =
        IAudioTrackSink::Create(webrtc::scoped_refptr<webrtc::AudioTrackInterface>(itrack), std::move(resources));
    if (!track->audio_sink)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    auto id = itrack->id();
    track->label = copy_c_str(id);
    if (!track->label)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->kind = MediaStreamTrackKindAudio;
    return track;
}

void rtc_add_video_track_frame(MediaStreamTrack *track, IVideoFrame *frame)
{
    assert(track);
    assert(frame);

    if (!track->video_source)
    {
        return;
    }

    auto *source = static_cast<IVideoTrackSource *>(track->video_source);
    auto video_frame = c_video_frame_into_webrtc_video_frame(frame);
    if (video_frame)
    {
        source->AddFrame(*video_frame);
    }
}

bool rtc_add_video_track_native_frame(MediaStreamTrack *track, const RTCNativeVideoFrame *frame)
{
    if (!track || !frame || !track->video_source)
    {
        return false;
    }

    // Reject anything librtc cannot hand to a GPU encoder unchanged.
    if (frame->width == 0 || frame->height == 0 || !frame->object)
    {
        return false;
    }

    if (frame->kind == RTCNativeFrameKindD3D11Texture && !frame->device)
    {
        return false;
    }

    auto video_frame = c_native_frame_into_webrtc_video_frame(frame);
    if (!video_frame)
    {
        return false;
    }

    auto *source = static_cast<IVideoTrackSource *>(track->video_source);
    source->AddFrame(*video_frame);
    return true;
}

void rtc_retain_native_video_frame(RTCNativeVideoHandle *handle)
{
    if (handle)
    {
        handle->references.fetch_add(1, std::memory_order_relaxed);
    }
}

void rtc_free_native_video_frame(RTCNativeVideoHandle *handle)
{
    if (!handle)
    {
        return;
    }

    if (handle->references.fetch_sub(1, std::memory_order_acq_rel) == 1)
    {
        // Release the backing decoded frame before the handle itself: the device
        // pointers it carries are only meaningful while that frame lives.
        if (handle->owner && handle->release_owner)
        {
            handle->release_owner(handle->owner);
        }

        delete handle;
    }
}

RTCNativeVideoHandle *rtc_video_frame_native(IVideoFrame *frame)
{
    if (!frame || frame->buffer_type != RTCVideoFrameBufferTypeNative)
    {
        return nullptr;
    }

    return frame->native_handle;
}

RTCTrackSinkRegistration *rtc_add_video_track_sink(MediaStreamTrack *track,
                                                   const RTCVideoTrackSink *sink,
                                                   TrackSinkCallback callback,
                                                   void *callback_ctx)
{
    if (!sink)
    {
        if (callback)
        {
            rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        }

        return nullptr;
    }

    if (!sink->on_frame || !sink->destroy || !callback)
    {
        if (sink->destroy)
        {
            sink->destroy(sink->ctx);
        }

        if (callback)
        {
            rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        }

        return nullptr;
    }

    if (!track)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        return nullptr;
    }

    if (!track->video_sink)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorTrackUnavailable, callback_ctx);
        return nullptr;
    }

    auto *track_sink = static_cast<IVideoTrackSink *>(track->video_sink)->CreateSink();
    if (!track_sink)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorResourceExhausted, callback_ctx);
        return nullptr;
    }

    auto *registration = new RTCTrackSinkRegistration{
        MediaStreamTrackKind::MediaStreamTrackKindVideo,
        track_sink,
        sink->destroy,
        sink->ctx,
    };

    track_sink->SetOnFrame(sink->ctx, sink->on_frame, callback, callback_ctx);
    return registration;
}

MediaStreamTrack *rtc_create_video_track(const char *label)
{
    assert(label);

    MediaStreamTrack *track = new MediaStreamTrack{};
    track->video_source = IVideoTrackSource::Create();
    if (!track->video_source)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->label = copy_c_str(label);
    if (!track->label)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->kind = MediaStreamTrackKindVideo;
    return track;
}

MediaStreamTrack *rtc_create_audio_track(const char *label)
{
    assert(label);

    MediaStreamTrack *track = new MediaStreamTrack{};
    track->audio_source = IAudioTrackSource::Create();
    if (!track->audio_source)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->label = copy_c_str(label);
    if (!track->label)
    {
        rtc_free_media_stream_track(track);
        return nullptr;
    }

    track->kind = MediaStreamTrackKindAudio;
    return track;
}

void rtc_add_audio_track_frame(MediaStreamTrack *track, IAudioFrame *frame)
{
    assert(track);
    assert(frame);
    assert(frame->data);

    if (frame->frames == 0 || frame->channels == 0 || frame->channels > 2 || frame->sample_rate <= 0)
    {
        return;
    }

    if (!track->audio_source)
    {
        return;
    }

    if (frame->frames > std::numeric_limits<size_t>::max() / frame->channels / sizeof(int16_t))
    {
        return;
    }

    const size_t expected_size = frame->frames * frame->channels * sizeof(int16_t);
    if (frame->size != 0 && frame->size < expected_size)
    {
        return;
    }

    frame->size = expected_size;
    auto *source = static_cast<IAudioTrackSource *>(track->audio_source);
    source->OnData(frame);
}

RTCTrackSinkRegistration *rtc_add_audio_track_sink(MediaStreamTrack *track,
                                                   const RTCAudioTrackSink *sink,
                                                   TrackSinkCallback callback,
                                                   void *callback_ctx)
{
    if (!sink)
    {
        if (callback)
        {
            rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        }

        return nullptr;
    }

    if (!sink->on_frame || !sink->destroy || !callback)
    {
        if (sink->destroy)
        {
            sink->destroy(sink->ctx);
        }

        if (callback)
        {
            rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        }

        return nullptr;
    }

    if (!track)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        return nullptr;
    }

    if (!track->audio_sink)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorTrackUnavailable, callback_ctx);
        return nullptr;
    }

    auto *track_sink = static_cast<IAudioTrackSink *>(track->audio_sink)->CreateSink();
    if (!track_sink)
    {
        sink->destroy(sink->ctx);
        rtc_error_callback(callback, RTCTrackSinkErrorResourceExhausted, callback_ctx);
        return nullptr;
    }

    auto *registration = new RTCTrackSinkRegistration{
        MediaStreamTrackKind::MediaStreamTrackKindAudio,
        track_sink,
        sink->destroy,
        sink->ctx,
    };

    track_sink->SetOnFrame(sink->ctx, sink->on_frame, callback, callback_ctx);
    return registration;
}

void rtc_free_track_sink(RTCTrackSinkRegistration *registration)
{
    if (!registration)
    {
        return;
    }

    if (registration->kind == MediaStreamTrackKind::MediaStreamTrackKindVideo)
    {
        auto *sink = static_cast<IVideoTrackSink *>(registration->sink);
        sink->RemoveOnFrame();
        sink->Release();
    }
    else if (registration->kind == MediaStreamTrackKind::MediaStreamTrackKindAudio)
    {
        auto *sink = static_cast<IAudioTrackSink *>(registration->sink);
        sink->RemoveOnFrame();
        sink->Release();
    }

    if (registration->destroy)
    {
        registration->destroy(registration->ctx);
    }

    delete registration;
}
