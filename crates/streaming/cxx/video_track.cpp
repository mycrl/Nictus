//
//  video_track.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "video_track.h"
#include "api/video/i420_buffer.h"
#include "lifecycle.h"
#include "peer_connection_resources.h"
#include "rtc_internal.h"
#include "thread.h"

/* IVideoSource */

void IVideoSource::AddOrUpdateSink(webrtc::VideoSinkInterface<webrtc::VideoFrame> *sink,
                                   const webrtc::VideoSinkWants &wants)
{
    if (!sink)
    {
        return;
    }

    // The adapter decides which frames to keep, so it has to see the sink's
    // requirements. Without this every frame after the first is dropped.
    _video_adapter.OnSinkWants(wants);

    _broadcaster.AddOrUpdateSink(sink, wants);
}

void IVideoSource::RemoveSink(webrtc::VideoSinkInterface<webrtc::VideoFrame> *sink)
{
    if (!sink)
    {
        return;
    }

    _broadcaster.RemoveSink(sink);
}

void IVideoSource::AddFrame(const webrtc::VideoFrame &original_frame)
{
    auto frame = _MaybePreprocess(original_frame);
    auto ret = _AdaptFrameResolution(frame);
    if (!ret.should_send)
    {
        return;
    }

    if (ret.resize)
    {
        _broadcaster.OnFrame(_ScaleFrame(frame, ret));
    }
    else
    {
        _broadcaster.OnFrame(frame);
    }
}

webrtc::VideoFrame IVideoSource::_MaybePreprocess(const webrtc::VideoFrame &frame)
{
    webrtc::MutexLock lock(&_lock);
    if (_preprocessor != nullptr)
    {
        return _preprocessor->Preprocess(frame);
    }
    else
    {
        return frame;
    }
}

webrtc::VideoFrame IVideoSource::_ScaleFrame(const webrtc::VideoFrame &original_frame, AdaptFrameResult &ret)
{
    auto source = original_frame.video_frame_buffer();
    if (!source || source->type() == webrtc::VideoFrameBuffer::Type::kNative)
    {
        // Native GPU buffers only carry an opaque handle. Downloading them
        // through ToI420 is unsupported, so keep the original frame.
        return original_frame;
    }

    auto scaled_buffer = webrtc::I420Buffer::Create(ret.width, ret.height);
    auto source_i420 = source->ToI420();
    if (!source_i420)
    {
        return original_frame;
    }

    scaled_buffer->ScaleFrom(*source_i420);
    auto new_frame_builder = webrtc::VideoFrame::Builder()
                                 .set_video_frame_buffer(scaled_buffer)
                                 .set_rotation(webrtc::VideoRotation::kVideoRotation_0)
                                 .set_timestamp_us(original_frame.timestamp_us())
                                 .set_id(original_frame.id());

    if (!original_frame.has_update_rect())
    {
        return new_frame_builder.build();
    }

    auto rect = original_frame.update_rect().ScaleWithFrame(original_frame.width(),
                                                            original_frame.height(),
                                                            0,
                                                            0,
                                                            original_frame.width(),
                                                            original_frame.height(),
                                                            ret.width,
                                                            ret.height);
    new_frame_builder.set_update_rect(rect);
    return new_frame_builder.build();
}

AdaptFrameResult IVideoSource::_AdaptFrameResolution(const webrtc::VideoFrame &frame)
{
    AdaptFrameResult ret;
    if (frame.video_frame_buffer()->type() == webrtc::VideoFrameBuffer::Type::kNative)
    {
        // The configured profile owns the native resolution. QualityScaler
        // still adjusts bitrate and frame rate, but resize is performed by the
        // hardware frame producer rather than on the CPU.
        ret.should_send = true;
        ret.cropped_width = frame.width();
        ret.cropped_height = frame.height();
        ret.width = frame.width();
        ret.height = frame.height();
        ret.resize = false;
        return ret;
    }

    ret.should_send = _video_adapter.AdaptFrameResolution(frame.width(),
                                                          frame.height(),
                                                          frame.timestamp_us() * 1000,
                                                          &ret.cropped_width,
                                                          &ret.cropped_height,
                                                          &ret.width,
                                                          &ret.height);
    ret.resize = ret.height != frame.height() || ret.width != frame.width();
    return ret;
}

/* IVideoTrackSource */

IVideoTrackSource::IVideoTrackSource() : VideoTrackSource(false)
{
}

IVideoTrackSource *IVideoTrackSource::Create()
{
    auto *source = new webrtc::RefCountedObject<IVideoTrackSource>();
    source->AddRef();
    return source;
}

void IVideoTrackSource::AddFrame(const webrtc::VideoFrame &frame)
{
    _source.AddFrame(frame);
}

webrtc::VideoSourceInterface<webrtc::VideoFrame> *IVideoTrackSource::source()
{
    return static_cast<webrtc::VideoSourceInterface<webrtc::VideoFrame> *>(&_source);
}

/* IVideoTrackSink */

IVideoTrackSink::IVideoTrackSink(webrtc::scoped_refptr<webrtc::VideoTrackInterface> track,
                                 std::shared_ptr<PeerConnectionResources> resources)
    : _track(std::move(track)), _resources(std::move(resources))
{
}

IVideoTrackSink::~IVideoTrackSink()
{
    RemoveOnFrame();
}

IVideoTrackSink *IVideoTrackSink::Create(webrtc::scoped_refptr<webrtc::VideoTrackInterface> track,
                                         std::shared_ptr<PeerConnectionResources> resources)
{
    if (!track || !resources || !resources->threads)
    {
        return nullptr;
    }

    auto *sink = new webrtc::RefCountedObject<IVideoTrackSink>(std::move(track), std::move(resources));
    sink->AddRef();
    return sink;
}

IVideoTrackSink *IVideoTrackSink::CreateSink() const
{
    return Create(_track, _resources);
}

void IVideoTrackSink::OnFrame(const webrtc::VideoFrame &frame)
{
    if (_resources && _resources->callback_gate && _resources->callback_gate->IsClosed())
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

    webrtc::scoped_refptr<IVideoTrackSink> self(this);
    webrtc::scoped_refptr<webrtc::VideoFrameBuffer> holder;
    auto *c_frame = new IVideoFrame{};
    if (webrtc_video_frame_into_c_video_frame(frame, c_frame, &holder))
    {
        void (*handler)(void *, IVideoFrame *) = nullptr;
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
            handler(ctx, c_frame);
            c_frame = nullptr;
        }
    }

    delete c_frame;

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

void IVideoTrackSink::SetOnFrame(void *ctx,
                                 void (*handler)(void *ctx, IVideoFrame *frame),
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
        webrtc::scoped_refptr<IVideoTrackSink> self(this);
        _resources->threads->worker_thread->PostTask(
            [self, operation = std::move(operation), callback, callback_ctx]()
            {
                if (self->_track)
                {
                    self->_track->AddOrUpdateSink(self.get(), self->_wants);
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

void IVideoTrackSink::RemoveOnFrame()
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
        _resources->threads->worker_thread->BlockingCall(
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
