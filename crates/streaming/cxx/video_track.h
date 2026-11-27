//
//  video_track.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_VIDEO_TRACK_H
#define LIBRTC_VIDEO_TRACK_H
#pragma once

#include "api/video/video_adapter.h"
#include "api/video/video_broadcaster.h"
#include "api/video/video_frame_buffer.h"
#include "base.h"
#include "frame.h"
#include "pc/video_track_source.h"
#include "rtc_base/synchronization/mutex.h"

#include <condition_variable>
#include <mutex>
#include <optional>
#include <thread>
#include <unordered_map>

class PeerConnectionResources;

/* video source */

struct AdaptFrameResult
{
    int cropped_width = 0;
    int cropped_height = 0;
    int width = 0;
    int height = 0;
    bool should_send = false;
    bool resize = false;
};

class FramePreprocessor
{
  public:
    virtual ~FramePreprocessor() = default;
    virtual webrtc::VideoFrame Preprocess(const webrtc::VideoFrame &frame) = 0;
};

class IVideoSource : public webrtc::VideoSourceInterface<webrtc::VideoFrame>
{
  public:
    void AddOrUpdateSink(webrtc::VideoSinkInterface<webrtc::VideoFrame> *sink,
                         const webrtc::VideoSinkWants &wants) override;
    void RemoveSink(webrtc::VideoSinkInterface<webrtc::VideoFrame> *sink) override;
    void AddFrame(const webrtc::VideoFrame &original_frame);

  private:
    webrtc::VideoFrame _MaybePreprocess(const webrtc::VideoFrame &frame);
    AdaptFrameResult _AdaptFrameResolution(const webrtc::VideoFrame &frame);
    webrtc::VideoFrame _ScaleFrame(const webrtc::VideoFrame &original_frame, AdaptFrameResult &ret);

    webrtc::Mutex _lock;
    webrtc::VideoBroadcaster _broadcaster;
    webrtc::VideoAdapter _video_adapter;
    std::unique_ptr<FramePreprocessor> _preprocessor RTC_GUARDED_BY(_lock);
};

class IVideoTrackSource : public webrtc::VideoTrackSource
{
  public:
    IVideoTrackSource();

    static IVideoTrackSource *Create();
    void AddFrame(const webrtc::VideoFrame &frame);

  protected:
    webrtc::VideoSourceInterface<webrtc::VideoFrame> *source() override;

  private:
    IVideoSource _source;
};

/* video sink */

class IVideoTrackSink : public webrtc::VideoSinkInterface<webrtc::VideoFrame>, public webrtc::RefCountInterface
{
  public:
    IVideoTrackSink(webrtc::scoped_refptr<webrtc::VideoTrackInterface> track,
                    std::shared_ptr<PeerConnectionResources> resources);
    ~IVideoTrackSink() override;
    static IVideoTrackSink *Create(webrtc::scoped_refptr<webrtc::VideoTrackInterface> track,
                                   std::shared_ptr<PeerConnectionResources> resources);
    IVideoTrackSink *CreateSink() const;
    void OnFrame(const webrtc::VideoFrame &frame);
    void SetOnFrame(void *ctx,
                    void (*handler)(void *ctx, IVideoFrame *frame),
                    TrackSinkCallback callback,
                    void *callback_ctx);
    void RemoveOnFrame();

  private:
    std::mutex _lifecycle_mutex;
    std::mutex _callback_mutex;
    std::condition_variable _callback_finished;
    std::optional<void (*)(void *ctx, IVideoFrame *frame)> _handler = std::nullopt;
    std::shared_ptr<PeerConnectionResources> _resources;
    webrtc::scoped_refptr<webrtc::VideoTrackInterface> _track;
    webrtc::VideoSinkWants _wants;
    void *_ctx = nullptr;
    bool _registered = false;
    bool _accepting_frames = false;
    std::unordered_map<std::thread::id, size_t> _callback_threads;
};

#endif // LIBRTC_VIDEO_TRACK_H
