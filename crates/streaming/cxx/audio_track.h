//
//  audio_track.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_AUDIO_TRACK_H
#define LIBRTC_AUDIO_TRACK_H
#pragma once

#include "api/audio_options.h"
#include "api/media_stream_interface.h"
#include "base.h"
#include "frame.h"
#include "rtc.h"
#include "rtc_base/synchronization/mutex.h"

#include <condition_variable>
#include <mutex>
#include <optional>
#include <set>
#include <thread>
#include <unordered_map>

class PeerConnectionResources;

/* audio source */

class IAudioTrackSource : public webrtc::AudioSourceInterface
{
  public:
    static IAudioTrackSource *Create();
    void RegisterObserver(webrtc::ObserverInterface *observer);
    void UnregisterObserver(webrtc::ObserverInterface *observer);
    void AddSink(webrtc::AudioTrackSinkInterface *sink);
    void RemoveSink(webrtc::AudioTrackSinkInterface *sink);
    const webrtc::AudioOptions options() const;
    SourceState state() const;
    bool remote() const;
    void OnData(IAudioFrame *frame);

  private:
    webrtc::Mutex _lock;
    std::set<webrtc::AudioTrackSinkInterface *> _sinks;
    int64_t _last_timestamp = -1;
};

/* audio sink */

class IAudioTrackSink : public webrtc::AudioTrackSinkInterface, public webrtc::RefCountInterface
{
  public:
    IAudioTrackSink(webrtc::scoped_refptr<webrtc::AudioTrackInterface> track,
                    std::shared_ptr<PeerConnectionResources> resources);
    ~IAudioTrackSink() override;
    static IAudioTrackSink *Create(webrtc::scoped_refptr<webrtc::AudioTrackInterface> track,
                                   std::shared_ptr<PeerConnectionResources> resources);
    IAudioTrackSink *CreateSink() const;
    void SetOnFrame(void *ctx,
                    void (*handler)(void *ctx, IAudioFrame *frame),
                    TrackSinkCallback callback,
                    void *callback_ctx);
    void RemoveOnFrame();
    void OnData(const void *audio_data,
                int bits_per_sample,
                int sample_rate,
                size_t number_of_channels,
                size_t number_of_frames,
                std::optional<int64_t> capture_timestamp_ms) override;

  private:
    std::mutex _lifecycle_mutex;
    std::mutex _callback_mutex;
    std::condition_variable _callback_finished;
    std::optional<void (*)(void *ctx, IAudioFrame *frame)> _handler = std::nullopt;

    void *_ctx = nullptr;
    std::shared_ptr<PeerConnectionResources> _resources;
    webrtc::scoped_refptr<webrtc::AudioTrackInterface> _track;
    bool _registered = false;
    bool _accepting_frames = false;
    std::unordered_map<std::thread::id, size_t> _callback_threads;
};

#endif // LIBRTC_AUDIO_TRACK_H
