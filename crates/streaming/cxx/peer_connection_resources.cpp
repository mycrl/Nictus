#include "peer_connection_resources.h"

#include "lifecycle.h"
#include "observer.h"
#include "thread.h"

PeerConnectionResources::~PeerConnectionResources()
{
    ClosePeerConnection();

    if (threads && threads->signaling_thread)
    {
        threads->signaling_thread->BlockingCall(
            [this]()
            {
                pc_factory = nullptr;
                observer = nullptr;
            });
    }

    threads.reset();
}

std::shared_ptr<PeerConnectionResources> PeerConnectionResources::Create()
{
    auto *resources = new PeerConnectionResources();
    return std::shared_ptr<PeerConnectionResources>(resources,
                                                    [](PeerConnectionResources *value)
                                                    {
                                                        run_deferred_cleanup(
                                                            [value]()
                                                            {
                                                                delete value;
                                                            });
                                                    });
}

void PeerConnectionResources::ClosePeerConnection()
{
    if (_closed)
    {
        return;
    }

    _closed = true;

    if (threads && threads->signaling_thread)
    {
        threads->signaling_thread->BlockingCall(
            [this]()
            {
                if (pc)
                {
                    pc->Close();
                    pc = nullptr;
                }

                observer = nullptr;
            });
    }
    else
    {
        pc = nullptr;
        observer = nullptr;
    }
}
