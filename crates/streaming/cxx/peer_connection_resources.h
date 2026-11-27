#ifndef LIBRTC_PEER_CONNECTION_RESOURCES_H
#define LIBRTC_PEER_CONNECTION_RESOURCES_H
#pragma once

#include "api/peer_connection_interface.h"

#include <memory>

class Observer;
class RtcCallbackGate;
class RtcThreads;

class PeerConnectionResources
{
  public:
    ~PeerConnectionResources();

    static std::shared_ptr<PeerConnectionResources> Create();
    void ClosePeerConnection();

    webrtc::scoped_refptr<webrtc::PeerConnectionInterface> pc;
    webrtc::scoped_refptr<webrtc::PeerConnectionFactoryInterface> pc_factory;
    std::shared_ptr<RtcThreads> threads;
    webrtc::scoped_refptr<Observer> observer;
    std::shared_ptr<RtcCallbackGate> callback_gate;

  private:
    bool _closed = false;
};

#endif // LIBRTC_PEER_CONNECTION_RESOURCES_H
