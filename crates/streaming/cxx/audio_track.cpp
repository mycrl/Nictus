//
//  audio_track.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "audio_track.h"
#include "lifecycle.h"
#include "peer_connection_resources.h"
#include "rtc_internal.h"
#include "thread.h"

/* IAudioTrackSink */

IAudioTrackSink::IAudioTrackSink(webrtc::scoped_refptr<webrtc::AudioTrackInterface> track,
                                 std::shared_ptr<PeerConnectionResources> resources)
    : _track(std::move(track)), _resources(std::move(resources))
{
}

IAudioTrackSink::~IAudioTrackSink()
{
    RemoveOnFrame();
}

IAudioTrackSink *IAudioTrackSink::Create(webrtc::scoped_refptr<webrtc::AudioTrackInterface> track,
                                         std::shared_ptr<PeerConnectionResources> resources)
{
    if (!track || !resources || !resources->threads)
    {
        return nullptr;
    }

    auto *sink = new webrtc::RefCountedObject<IAudioTrackSink>(std::move(track), std::move(resources));
    sink->AddRef();
    return sink;
}

IAudioTrackSink *IAudioTrackSink::CreateSink() const
{
    return Create(_track, _resources);
}

void IAudioTrackSink::OnData(const void *audio_data,
                             int bits_per_sample,
                             int sample_rate,
                             size_t number_of_channels,
                             size_t number_of_frames,
                             std::optional<int64_t> capture_timestamp_ms)
{
    if (!audio_data || (_resources && _resources->callback_gate && _resources->callback_gate->IsClosed()))
    {
        return;
    }

    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        if (!_accepting_frames || !_handler.has_value())
        {
            return;
        }

        ++_callback_threads[std::this_thread::get_id()];
    }

    webrtc::scoped_refptr<IAudioTrackSink> self(this);
    auto frames = pcm_into_c_audio_frame((const int16_t *)audio_data,
                                         sample_rate,
                                         number_of_channels,
                                         number_of_frames,
                                         capture_timestamp_ms.value_or(0));
    void (*handler)(void *, IAudioFrame *) = nullptr;
    void *ctx = nullptr;
    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        if (_handler.has_value())
        {
            handler = _handler.value();
            ctx = _ctx;
        }
    }
    if (handler)
    {
        handler(ctx, frames);
    }

    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        auto callback_thread = _callback_threads.find(std::this_thread::get_id());
        if (callback_thread != _callback_threads.end() && --callback_thread->second == 0)
        {
            _callback_threads.erase(callback_thread);
        }

        if (_callback_threads.empty())
        {
            _callback_finished.notify_all();
        }
    }
}

void IAudioTrackSink::SetOnFrame(void *ctx,
                                 void (*handler)(void *ctx, IAudioFrame *frame),
                                 TrackSinkCallback callback,
                                 void *callback_ctx)
{
    if (!callback)
    {
        return;
    }

    if (!handler)
    {
        rtc_error_callback(callback, RTCTrackSinkErrorInvalidArgument, callback_ctx);
        return;
    }

    if (!_track)
    {
        rtc_error_callback(callback, RTCTrackSinkErrorTrackUnavailable, callback_ctx);
        return;
    }

    if (!_resources || !_resources->threads || (_resources->callback_gate && _resources->callback_gate->IsClosed()))
    {
        rtc_error_callback(callback, RTCTrackSinkErrorPeerConnectionClosed, callback_ctx);
        return;
    }

    RtcCallbackGate::Scope operation;
    if (_resources->callback_gate)
    {
        operation = _resources->callback_gate->Enter();
        if (!operation)
        {
            rtc_error_callback(callback, RTCTrackSinkErrorPeerConnectionClosed, callback_ctx);
            return;
        }
    }

    std::lock_guard<std::mutex> lifecycle_lock(_lifecycle_mutex);

    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        _handler = handler;
        _ctx = ctx;
        _accepting_frames = true;
    }

    if (!_registered)
    {
        _registered = true;
        webrtc::scoped_refptr<IAudioTrackSink> self(this);
        _resources->threads->signaling_thread->PostTask(
            [self, operation = std::move(operation), callback, callback_ctx]()
            {
                if (self->_track)
                {
                    self->_track->AddSink(self.get());
                    callback(RTCTrackSinkErrorNone, callback_ctx);
                }
                else
                {
                    rtc_error_callback(callback, RTCTrackSinkErrorTrackUnavailable, callback_ctx);
                }
            });

        return;
    }

    callback(RTCTrackSinkErrorNone, callback_ctx);
}

void IAudioTrackSink::RemoveOnFrame()
{
    std::lock_guard<std::mutex> lifecycle_lock(_lifecycle_mutex);
    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        _accepting_frames = false;
        _handler = std::nullopt;
        _ctx = nullptr;
    }

    if (_registered && _track)
    {
        _resources->threads->signaling_thread->BlockingCall(
            [this]()
            {
                if (_registered)
                {
                    _track->RemoveSink(this);
                    _registered = false;
                }
            });
    }

    std::unique_lock<std::mutex> lock(_callback_mutex);
    if (!_callback_threads.empty() && !_callback_threads.contains(std::this_thread::get_id()))
    {
        _callback_finished.wait(lock,
                                [this]()
                                {
                                    return _callback_threads.empty();
                                });
    }
}

/* IAudioTrackSource */

IAudioTrackSource *IAudioTrackSource::Create()
{
    auto *source = new webrtc::RefCountedObject<IAudioTrackSource>();
    source->AddRef();
    return source;
}

void IAudioTrackSource::RegisterObserver(webrtc::ObserverInterface *observer)
{
    assert(observer);

    observer->OnChanged();
}

void IAudioTrackSource::UnregisterObserver(webrtc::ObserverInterface *observer)
{
}

void IAudioTrackSource::AddSink(webrtc::AudioTrackSinkInterface *sink)
{
    if (!sink)
    {
        return;
    }

    webrtc::MutexLock lock(&_lock);
    _sinks.insert(sink);
}

void IAudioTrackSource::RemoveSink(webrtc::AudioTrackSinkInterface *sink)
{
    if (!sink)
    {
        return;
    }

    webrtc::MutexLock lock(&_lock);
    _sinks.erase(sink);
}

const webrtc::AudioOptions IAudioTrackSource::options() const
{
    webrtc::AudioOptions options;
#if defined(WEBRTC_IOS)
    options.ios_force_software_aec_HACK = true;
#endif
    options.echo_cancellation = false;
    options.auto_gain_control = false;
    options.noise_suppression = false;
    return options;
}

webrtc::AudioSourceInterface::SourceState IAudioTrackSource::state() const
{
    return SourceState::kLive;
}

bool IAudioTrackSource::remote() const
{
    return false;
}

void IAudioTrackSource::OnData(IAudioFrame *frame)
{
    if (!frame || !frame->data)
    {
        return;
    }

    webrtc::MutexLock lock(&_lock);
    if (frame->timestamp >= 0 && frame->timestamp < _last_timestamp)
    {
        return;
    }

    _last_timestamp = frame->timestamp;
    for (auto *sink : _sinks)
    {
        sink->OnData(frame->data, 16, frame->sample_rate, frame->channels, frame->frames, frame->timestamp);
    }
}

void rtc_free_audio_frame(IAudioFrame *frame)
{
    delete frame;
}
