//
//  thread.h
//  rtc
//
//  Created by Mr.Panda on 2023/8/8.
//

#ifndef LIBRTC_THREAD_H
#define LIBRTC_THREAD_H
#pragma once

#include "api/task_queue/default_task_queue_factory.h"
#include "rtc.h"
#include "rtc_base/thread.h"

#include <memory>

class RtcThreads
{
  public:
    RtcThreads();
    ~RtcThreads();

    static std::shared_ptr<RtcThreads> Create();
    bool OwnsCurrentThread() const;

    std::unique_ptr<webrtc::Thread> worker_thread;
    std::unique_ptr<webrtc::Thread> network_thread;
    std::unique_ptr<webrtc::Thread> signaling_thread;
    std::unique_ptr<webrtc::TaskQueueFactory> task_queue_factory;
};

#endif // LIBRTC_THREAD_H
