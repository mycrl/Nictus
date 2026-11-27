//
//  observer.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "observer.h"
#include "api/peer_connection_interface.h"
#include "peer_connection_resources.h"
#include "rtc_internal.h"

/* connection state */

PeerConnectionState webrtc_peer_connection_state_into_c_peer_connection_state(
    webrtc::PeerConnectionInterface::PeerConnectionState state)
{
    if (state == webrtc::PeerConnectionInterface::PeerConnectionState::kNew)
    {
        return PeerConnectionStateNew;
    }
    else if (state == webrtc::PeerConnectionInterface::PeerConnectionState::kConnecting)
    {
        return PeerConnectionStateConnecting;
    }
    else if (state == webrtc::PeerConnectionInterface::PeerConnectionState::kConnected)
    {
        return PeerConnectionStateConnected;
    }
    else if (state == webrtc::PeerConnectionInterface::PeerConnectionState::kDisconnected)
    {
        return PeerConnectionStateDisconnected;
    }
    else if (state == webrtc::PeerConnectionInterface::PeerConnectionState::kClosed)
    {
        return PeerConnectionStateClose;
    }
    else
    {
        return PeerConnectionStateFailed;
    }
}

/* signaling state */

SignalingState webrtc_signaling_state_into_c_signaling_state(webrtc::PeerConnectionInterface::SignalingState state)
{
    if (state == webrtc::PeerConnectionInterface::SignalingState::kStable)
    {
        return SignalingStateStable;
    }
    else if (state == webrtc::PeerConnectionInterface::SignalingState::kHaveLocalOffer)
    {
        return SignalingStateHaveLocalOffer;
    }
    else if (state == webrtc::PeerConnectionInterface::SignalingState::kHaveLocalPrAnswer)
    {
        return SignalingStateHaveLocalPrAnswer;
    }
    else if (state == webrtc::PeerConnectionInterface::SignalingState::kHaveRemoteOffer)
    {
        return SignalingStateHaveRemoteOffer;
    }
    else if (state == webrtc::PeerConnectionInterface::SignalingState::kHaveRemotePrAnswer)
    {
        return SignalingStateHaveRemotePrAnswer;
    }
    else
    {
        return SignalingStateClosed;
    }
}

/* ice gathering state */

IceGatheringState webrtc_ice_gathering_state_into_c_ice_gathering_state(
    webrtc::PeerConnectionInterface::IceGatheringState state)
{
    if (state == webrtc::PeerConnectionInterface::IceGatheringState::kIceGatheringNew)
    {
        return IceGatheringStateNew;
    }
    else if (state == webrtc::PeerConnectionInterface::IceGatheringState::kIceGatheringGathering)
    {
        return IceGatheringStateGathering;
    }
    else
    {
        return IceGatheringStateComplete;
    }
}

/* ice connection state */

IceConnectionState webrtc_ice_connection_state_into_c_ice_connection_state(
    webrtc::PeerConnectionInterface::IceConnectionState state)
{
    if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionNew)
    {
        return IceConnectionStateNew;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionChecking)
    {
        return IceConnectionStateChecking;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionConnected)
    {
        return IceConnectionStateConnected;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionCompleted)
    {
        return IceConnectionStateCompleted;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionFailed)
    {
        return IceConnectionStateFailed;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionDisconnected)
    {
        return IceConnectionStateDisconnected;
    }
    else if (state == webrtc::PeerConnectionInterface::IceConnectionState::kIceConnectionClosed)
    {
        return IceConnectionStateClosed;
    }
    else
    {
        return IceConnectionStateMax;
    }
}

Observer::Observer(RTCObserver *observer,
                   std::shared_ptr<RtcCallbackGate> callback_gate,
                   std::weak_ptr<PeerConnectionResources> resources)
    : _callback_gate(std::move(callback_gate)), _resources(std::move(resources))
{
    if (observer)
    {
        _observer = *observer;
    }
}

webrtc::scoped_refptr<Observer> Observer::Create(RTCObserver *observer,
                                                 std::shared_ptr<RtcCallbackGate> callback_gate,
                                                 std::weak_ptr<PeerConnectionResources> resources)
{
    if (!observer || !callback_gate)
    {
        return nullptr;
    }

    return webrtc::make_ref_counted<Observer>(observer, std::move(callback_gate), std::move(resources));
}

void Observer::OnSignalingChange(webrtc::PeerConnectionInterface::SignalingState state)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_signaling_change)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    _observer.on_signaling_change(_observer.ctx, webrtc_signaling_state_into_c_signaling_state(state));
}

void Observer::OnDataChannel(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_datachannel || !data_channel)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    auto resources = _resources.lock();
    if (!resources)
    {
        return;
    }

    auto channel = create_data_channel(data_channel, resources);
    if (!channel)
    {
        return;
    }

    _observer.on_datachannel(_observer.ctx, channel);
}

void Observer::OnRenegotiationNeeded()
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_renegotiation_needed)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    _observer.on_renegotiation_needed(_observer.ctx);
}

void Observer::OnIceGatheringChange(webrtc::PeerConnectionInterface::IceGatheringState state)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_ice_gathering_change)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    _observer.on_ice_gathering_change(_observer.ctx, webrtc_ice_gathering_state_into_c_ice_gathering_state(state));
}

void Observer::OnIceCandidate(const webrtc::IceCandidateInterface *candidate)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_ice_candidate || !candidate)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    auto ice_candidate = webrtc_ice_candidate_into_c_ice_candidate((webrtc::IceCandidateInterface *)candidate);
    if (!ice_candidate)
    {
        return;
    }

    _observer.on_ice_candidate(_observer.ctx, ice_candidate);
    free_ice_candidate(ice_candidate);
}

void Observer::OnConnectionChange(webrtc::PeerConnectionInterface::PeerConnectionState state)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_connection_change)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    _observer.on_connection_change(_observer.ctx, webrtc_peer_connection_state_into_c_peer_connection_state(state));
}

void Observer::OnIceConnectionChange(webrtc::PeerConnectionInterface::IceConnectionState state)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_ice_connection_change)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    _observer.on_ice_connection_change(_observer.ctx, webrtc_ice_connection_state_into_c_ice_connection_state(state));
}

void Observer::OnTrack(webrtc::scoped_refptr<webrtc::RtpTransceiverInterface> transceiver)
{
    auto callback = _callback_gate->Enter();
    if (!callback || !_observer.on_track || !transceiver)
    {
        return;
    }

    webrtc::scoped_refptr<Observer> self(this);

    auto receiver = transceiver->receiver();
    if (!receiver)
    {
        return;
    }

    auto track = receiver->track();
    if (!track)
    {
        return;
    }

    auto resources = _resources.lock();
    if (!resources)
    {
        return;
    }

    if (track->kind() == webrtc::MediaStreamTrackInterface::kVideoKind)
    {
        auto c_track = webrtc_video_track_into_media_stream_track(
            static_cast<webrtc::VideoTrackInterface *>(track.get()), resources);
        if (c_track)
        {
            _observer.on_track(_observer.ctx, c_track);
        }
    }
    else if (track->kind() == webrtc::MediaStreamTrackInterface::kAudioKind)
    {
        auto c_track = webrtc_audio_track_into_media_stream_track(
            static_cast<webrtc::AudioTrackInterface *>(track.get()), resources);
        if (c_track)
        {
            _observer.on_track(_observer.ctx, c_track);
        }
    }
}

CreateDescObserver::CreateDescObserver(CreateDescCallback callback,
                                       void *ctx,
                                       std::shared_ptr<RtcCallbackGate> callback_gate,
                                       RtcCallbackGate::Scope operation)
    : _callback(callback), _ctx(ctx), _callback_gate(std::move(callback_gate)), _operation(std::move(operation))
{
    if (!callback)
    {
        _callback = nullptr;
    }
}

webrtc::scoped_refptr<CreateDescObserver> CreateDescObserver::Create(CreateDescCallback callback,
                                                                     void *ctx,
                                                                     std::shared_ptr<RtcCallbackGate> callback_gate,
                                                                     RtcCallbackGate::Scope operation)
{
    if (!callback || !callback_gate)
    {
        return nullptr;
    }

    return webrtc::make_ref_counted<CreateDescObserver>(callback, ctx, std::move(callback_gate), std::move(operation));
}

void CreateDescObserver::OnSuccess(webrtc::SessionDescriptionInterface *desc)
{
    if (!_callback)
    {
        return;
    }

    std::unique_ptr<webrtc::SessionDescriptionInterface> owned_desc(desc);
    auto callback = _callback_gate->Enter();
    if (!callback)
    {
        return;
    }

    auto res = webrtc_session_description_into_c_session_description(owned_desc.get());
    if (!res)
    {
        rtc_error_callback(_callback, RTCCreateDescriptionErrorSerializationFailed, _ctx);
        return;
    }

    _callback(RTCCreateDescriptionErrorNone, res, _ctx);
    free_session_description(res);
}

void CreateDescObserver::OnFailure(webrtc::RTCError error)
{
    auto callback = _callback_gate->Enter();
    if (!callback)
    {
        return;
    }

    if (_callback)
    {
        rtc_error_callback(_callback, RTCCreateDescriptionErrorWebRtcFailure, _ctx);
    }
}

SetDescObserver::SetDescObserver(SetDescCallback callback,
                                 void *ctx,
                                 std::shared_ptr<RtcCallbackGate> callback_gate,
                                 RtcCallbackGate::Scope operation)
    : _callback(callback), _ctx(ctx), _callback_gate(std::move(callback_gate)), _operation(std::move(operation))
{
    if (!callback)
    {
        _callback = nullptr;
    }
}

webrtc::scoped_refptr<SetDescObserver> SetDescObserver::Create(SetDescCallback callback,
                                                               void *ctx,
                                                               std::shared_ptr<RtcCallbackGate> callback_gate,
                                                               RtcCallbackGate::Scope operation)
{
    if (!callback || !callback_gate)
    {
        return nullptr;
    }

    return webrtc::make_ref_counted<SetDescObserver>(callback, ctx, std::move(callback_gate), std::move(operation));
}

void SetDescObserver::OnSuccess()
{
    auto callback = _callback_gate->Enter();
    if (!callback)
    {
        return;
    }

    if (_callback)
    {
        _callback(RTCSetDescriptionErrorNone, _ctx);
    }
}

void SetDescObserver::OnFailure(webrtc::RTCError error)
{
    auto callback = _callback_gate->Enter();
    if (!callback)
    {
        return;
    }

    if (_callback)
    {
        rtc_error_callback(_callback, RTCSetDescriptionErrorWebRtcFailure, _ctx);
    }
}

RemoteSetDescObserver::RemoteSetDescObserver(SetDescCallback callback,
                                             void *ctx,
                                             std::shared_ptr<RtcCallbackGate> callback_gate,
                                             RtcCallbackGate::Scope operation)
    : _callback(callback), _ctx(ctx), _callback_gate(std::move(callback_gate)), _operation(std::move(operation))
{
    if (!callback)
    {
        _callback = nullptr;
    }
}

webrtc::scoped_refptr<RemoteSetDescObserver> RemoteSetDescObserver::Create(
    SetDescCallback callback,
    void *ctx,
    std::shared_ptr<RtcCallbackGate> callback_gate,
    RtcCallbackGate::Scope operation)
{
    if (!callback || !callback_gate)
    {
        return nullptr;
    }

    return webrtc::make_ref_counted<RemoteSetDescObserver>(
        callback, ctx, std::move(callback_gate), std::move(operation));
}

void RemoteSetDescObserver::OnSetRemoteDescriptionComplete(webrtc::RTCError error)
{
    auto callback = _callback_gate->Enter();
    if (!callback)
    {
        return;
    }

    if (_callback)
    {
        if (error.ok())
        {
            _callback(RTCSetDescriptionErrorNone, _ctx);
        }
        else
        {
            rtc_error_callback(_callback, RTCSetDescriptionErrorWebRtcFailure, _ctx);
        }
    }
}
