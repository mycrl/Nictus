//
//  observer.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_OBSERVER_H
#define LIBRTC_OBSERVER_H
#pragma once

#include "api/make_ref_counted.h"
#include "api/peer_connection_interface.h"
#include "data_channel.h"
#include "ice_candidate.h"
#include "lifecycle.h"
#include "media_stream_track.h"
#include "rtc.h"
#include "session_description.h"

#include <memory>

class PeerConnectionResources;

class Observer : public webrtc::PeerConnectionObserver, public webrtc::RefCountInterface
{
  public:
    Observer(RTCObserver *observer,
             std::shared_ptr<RtcCallbackGate> callback_gate,
             std::weak_ptr<PeerConnectionResources> resources);

    static webrtc::scoped_refptr<Observer> Create(RTCObserver *observer,
                                                  std::shared_ptr<RtcCallbackGate> callback_gate,
                                                  std::weak_ptr<PeerConnectionResources> resources);
    void OnSignalingChange(webrtc::PeerConnectionInterface::SignalingState state);
    void OnDataChannel(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel);
    void OnIceGatheringChange(webrtc::PeerConnectionInterface::IceGatheringState state);
    void OnIceCandidate(const webrtc::IceCandidateInterface *candidate);
    void OnRenegotiationNeeded();
    void OnIceConnectionChange(webrtc::PeerConnectionInterface::IceConnectionState state);
    void OnTrack(webrtc::scoped_refptr<webrtc::RtpTransceiverInterface> transceiver);
    void OnConnectionChange(webrtc::PeerConnectionInterface::PeerConnectionState state);

  private:
    RTCObserver _observer{};
    std::shared_ptr<RtcCallbackGate> _callback_gate;
    std::weak_ptr<PeerConnectionResources> _resources;
};

class CreateDescObserver : public webrtc::CreateSessionDescriptionObserver
{
  public:
    CreateDescObserver(CreateDescCallback callback,
                       void *ctx,
                       std::shared_ptr<RtcCallbackGate> callback_gate,
                       RtcCallbackGate::Scope operation);

    static webrtc::scoped_refptr<CreateDescObserver> Create(CreateDescCallback callback,
                                                            void *ctx,
                                                            std::shared_ptr<RtcCallbackGate> callback_gate,
                                                            RtcCallbackGate::Scope operation);

    // This callback transfers the ownership of the `desc`.
    // TODO(deadbeef): Make this take an std::unique_ptr<> to avoid confusion
    // around ownership.
    void OnSuccess(webrtc::SessionDescriptionInterface *desc);

    // The OnFailure callback takes an RTCError, which consists of an
    // error code and a string.
    // RTCError is non-copyable, so it must be passed using std::move.
    // Earlier versions of the API used a string argument. This version
    // is removed; its functionality was the same as passing
    // error.message.
    void OnFailure(webrtc::RTCError error);

  private:
    CreateDescCallback _callback = nullptr;
    void *_ctx = nullptr;
    std::shared_ptr<RtcCallbackGate> _callback_gate;
    RtcCallbackGate::Scope _operation;
};

class SetDescObserver : public webrtc::SetSessionDescriptionObserver
{
  public:
    SetDescObserver(SetDescCallback callback,
                    void *ctx,
                    std::shared_ptr<RtcCallbackGate> callback_gate,
                    RtcCallbackGate::Scope operation);

    static webrtc::scoped_refptr<SetDescObserver> Create(SetDescCallback callback,
                                                         void *ctx,
                                                         std::shared_ptr<RtcCallbackGate> callback_gate,
                                                         RtcCallbackGate::Scope operation);
    virtual void OnSuccess();

    // See description in CreateSessionDescriptionObserver for OnFailure.
    virtual void OnFailure(webrtc::RTCError error);

  private:
    SetDescCallback _callback = nullptr;
    void *_ctx = nullptr;
    std::shared_ptr<RtcCallbackGate> _callback_gate;
    RtcCallbackGate::Scope _operation;
};

class RemoteSetDescObserver : public webrtc::SetRemoteDescriptionObserverInterface
{
  public:
    RemoteSetDescObserver(SetDescCallback callback,
                          void *ctx,
                          std::shared_ptr<RtcCallbackGate> callback_gate,
                          RtcCallbackGate::Scope operation);

    static webrtc::scoped_refptr<RemoteSetDescObserver> Create(SetDescCallback callback,
                                                               void *ctx,
                                                               std::shared_ptr<RtcCallbackGate> callback_gate,
                                                               RtcCallbackGate::Scope operation);
    void OnSetRemoteDescriptionComplete(webrtc::RTCError error) override;

  private:
    SetDescCallback _callback = nullptr;
    void *_ctx = nullptr;
    std::shared_ptr<RtcCallbackGate> _callback_gate;
    RtcCallbackGate::Scope _operation;
};

PeerConnectionState webrtc_peer_connection_state_into_c_peer_connection_state(
    webrtc::PeerConnectionInterface::PeerConnectionState state);
SignalingState webrtc_signaling_state_into_c_signaling_state(webrtc::PeerConnectionInterface::SignalingState state);
IceGatheringState webrtc_ice_gathering_state_into_c_ice_gathering_state(
    webrtc::PeerConnectionInterface::IceGatheringState state);
IceConnectionState webrtc_ice_connection_state_into_c_ice_connection_state(
    webrtc::PeerConnectionInterface::IceConnectionState state);

#endif // LIBRTC_OBSERVER_H
