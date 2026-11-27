//
//  thread.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/8/8.
//

#include "thread.h"
#include "lifecycle.h"

RtcThreads::RtcThreads()
    : worker_thread(webrtc::Thread::Create())
    , network_thread(webrtc::Thread::CreateWithSocketServer())
    , signaling_thread(webrtc::Thread::CreateWithSocketServer())
    , task_queue_factory(webrtc::CreateDefaultTaskQueueFactory())
{
    worker_thread->SetName("librtc::worker_thread", nullptr);
    network_thread->SetName("librtc::network_thread", nullptr);
    signaling_thread->SetName("librtc::signaling_thread", nullptr);
    worker_thread->Start();
    network_thread->Start();
    signaling_thread->Start();
}

RtcThreads::~RtcThreads()
{
    worker_thread->Stop();
    network_thread->Stop();
    signaling_thread->Stop();
}

std::shared_ptr<RtcThreads> RtcThreads::Create()
{
    auto *threads = new RtcThreads();
    return std::shared_ptr<RtcThreads>(threads,
                                       [](RtcThreads *value)
                                       {
                                           if (value->OwnsCurrentThread())
                                           {
                                               run_deferred_cleanup(
                                                   [value]()
                                                   {
                                                       delete value;
                                                   });
                                           }
                                           else
                                           {
                                               delete value;
                                           }
                                       });
}

bool RtcThreads::OwnsCurrentThread() const
{
    return worker_thread->IsCurrent() || network_thread->IsCurrent() || signaling_thread->IsCurrent();
}
