//
//  peer_connection.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "api/audio_codecs/builtin_audio_decoder_factory.h"
#include "api/audio_codecs/builtin_audio_encoder_factory.h"
#include "api/create_peerconnection_factory.h"
#include "api/field_trials_view.h"
#include "api/transport/bitrate_settings.h"
#include "rtc_base/ssl_adapter.h"
#if defined(WEBRTC_WIN)
#include "rtc_base/win32_socket_init.h"
#endif
#include "audio_device_module.h"
#include "codec.h"
#include "lifecycle.h"
#include "observer.h"
#include "peer_connection_config.h"
#include "peer_connection_resources.h"
#include "rtc_internal.h"
#include "thread.h"

#include <cassert>
#include <cstdio>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>

namespace
{
class FieldTrialsConfig final : public webrtc::FieldTrialsView
{
  public:
    explicit FieldTrialsConfig(absl::string_view value)
    {
        valid_ = Parse(value);
    }

    bool valid() const
    {
        return valid_;
    }

    std::string Lookup(absl::string_view key) const override
    {
        auto value = values_.find(std::string(key));
        return value == values_.end() ? std::string() : value->second;
    }

    std::unique_ptr<webrtc::FieldTrialsView> CreateCopy() const override
    {
        return std::make_unique<FieldTrialsConfig>(*this);
    }

  private:
    static absl::string_view Next(absl::string_view &value)
    {
        auto separator = value.find('/');
        if (separator == absl::string_view::npos)
        {
            return {};
        }

        auto result = value.substr(0, separator);
        value.remove_prefix(separator + 1);

        return result;
    }

    bool Parse(absl::string_view value)
    {
        while (!value.empty())
        {
            auto key = Next(value);
            auto trial_value = Next(value);
            if (key.empty() || trial_value.empty())
            {
                return false;
            }

            auto [entry, inserted] = values_.emplace(key, trial_value);
            if (!inserted && entry->second != trial_value)
            {
                return false;
            }
        }

        return true;
    }

    bool valid_ = false;
    std::unordered_map<std::string, std::string> values_;
};

std::mutex ssl_mutex;
bool ssl_initialized = false;
bool ssl_shutdown = false;
#if defined(WEBRTC_WIN)
std::unique_ptr<webrtc::WinsockInitializer> winsock_initializer;
#endif

bool ensure_ssl_initialized()
{
    std::lock_guard<std::mutex> lock(ssl_mutex);
    if (ssl_shutdown)
    {
        return false;
    }

    if (!ssl_initialized)
    {
#if defined(WEBRTC_WIN)
        if (!winsock_initializer)
        {
            auto initializer = std::make_unique<webrtc::WinsockInitializer>();
            if (initializer->error() != 0)
            {
                return false;
            }

            winsock_initializer = std::move(initializer);
        }
#endif

        ssl_initialized = webrtc::InitializeSSL();
    }

    return ssl_initialized;
}

void destroy_codec_implementations(const RTCVideoCodecImplementation *codecs)
{
    if (!codecs || codecs->size < sizeof(RTCVideoCodecImplementation))
    {
        return;
    }

    if (codecs->encoder && codecs->encoder->methods && codecs->encoder->methods->destroy)
    {
        codecs->encoder->methods->destroy(codecs->encoder);
    }

    if (codecs->decoder && codecs->decoder->methods && codecs->decoder->methods->destroy)
    {
        codecs->decoder->methods->destroy(codecs->decoder);
    }
}

void shutdown_ssl()
{
    std::lock_guard<std::mutex> lock(ssl_mutex);
    if (!ssl_initialized)
    {
#if defined(WEBRTC_WIN)
        winsock_initializer.reset();
#endif
        ssl_shutdown = true;
        return;
    }

    webrtc::CleanupSSL();
    ssl_initialized = false;
#if defined(WEBRTC_WIN)
    winsock_initializer.reset();
#endif
    ssl_shutdown = true;
}

void destroy_peer_connection(RTCPeerConnection *rtc)
{
    if (!rtc)
    {
        return;
    }

    if (!rtc->resources)
    {
        delete rtc;
        return;
    }

    auto resources = rtc->resources;
    auto finalize = [rtc, resources]()
    {
        if (resources->callback_gate)
        {
            resources->callback_gate->WaitForActive();
        }

        resources->ClosePeerConnection();
        rtc->resources.reset();
        delete rtc;
    };

    if (resources->threads && resources->threads->OwnsCurrentThread())
    {
        if (resources->callback_gate)
        {
            resources->callback_gate->Close();
        }

        run_deferred_cleanup(std::move(finalize));
        return;
    }

    if (resources->callback_gate)
    {
        resources->callback_gate->CloseAndWait();
    }

    finalize();
}

RtcCallbackGate::Scope enter_operation(RTCPeerConnection *rtc)
{
    return rtc && rtc->resources && rtc->resources->callback_gate ? rtc->resources->callback_gate->Enter()
                                                                  : RtcCallbackGate::Scope();
}
} // namespace

bool rtc_initialize()
{
    return ensure_ssl_initialized();
}

uint32_t rtc_get_abi_version()
{
    return LIBRTC_ABI_VERSION;
}

void rtc_shutdown()
{
    wait_for_deferred_cleanup();
    rtc_remove_log_handler();
    shutdown_ssl();
}

void rtc_close_peer_connection(void *peer)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);

    destroy_peer_connection(rtc);
}

bool rtc_set_video_track_sender_params(void *peer,
                                       MediaStreamTrack *track,
                                       uint32_t min_bitrate_bps,
                                       uint32_t max_bitrate_bps,
                                       double max_framerate)
{
    auto *rtc = rtc_peer_connection(peer);
    auto *sender_state = media_stream_track_sender(track);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads || !track || !sender_state ||
        !sender_state->value.has_value() || track->kind != MediaStreamTrackKindVideo ||
        min_bitrate_bps > max_bitrate_bps || max_bitrate_bps == 0 || max_framerate <= 0)
    {
        return false;
    }

    auto resources = rtc->resources;
    return resources->threads->signaling_thread->BlockingCall(
        [sender = sender_state->value.value(), min_bitrate_bps, max_bitrate_bps, max_framerate]()
        {
            auto parameters = sender->GetParameters();
            if (parameters.encodings.empty())
            {
                return false;
            }

            for (auto &encoding : parameters.encodings)
            {
                encoding.max_bitrate_bps = static_cast<int>(max_bitrate_bps);
                encoding.min_bitrate_bps = static_cast<int>(min_bitrate_bps);
                encoding.max_framerate = max_framerate;
            }

            return sender->SetParameters(parameters).ok();
        });
}

bool rtc_set_peer_connection_bitrate(void *peer, RTCBitrateSettings settings)
{
    auto *rtc = rtc_peer_connection(peer);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads)
    {
        return false;
    }

    webrtc::BitrateSettings bitrate;
    if (settings.min_bitrate_bps >= 0)
    {
        bitrate.min_bitrate_bps = settings.min_bitrate_bps;
    }
    if (settings.start_bitrate_bps >= 0)
    {
        bitrate.start_bitrate_bps = settings.start_bitrate_bps;
    }
    if (settings.max_bitrate_bps >= 0)
    {
        bitrate.max_bitrate_bps = settings.max_bitrate_bps;
    }

    auto resources = rtc->resources;
    return resources->threads->signaling_thread->BlockingCall(
        [pc = resources->pc, bitrate]()
        {
            return pc->SetBitrate(bitrate).ok();
        });
}

void *rtc_create_peer_connection_with_codecs(const RTCPeerConnectionConfigure *c_config,
                                             const RTCVideoCodecImplementation *codecs,
                                             const RTCObserver *observer)
{
    if ((codecs && codecs->size < sizeof(RTCVideoCodecImplementation)) || !observer || !ensure_ssl_initialized())
    {
        destroy_codec_implementations(codecs);
        return nullptr;
    }

    std::unique_ptr<webrtc::FieldTrialsView> field_trials;
    if (c_config && c_config->field_trials)
    {
        auto parsed = std::make_unique<FieldTrialsConfig>(c_config->field_trials);
        if (!parsed->valid())
        {
            destroy_codec_implementations(codecs);
            return nullptr;
        }

        field_trials = std::move(parsed);
    }

    std::unique_ptr<webrtc::VideoEncoderFactory> video_encoder_factory =
        codecs && codecs->encoder ? std::unique_ptr<webrtc::VideoEncoderFactory>(
                                        std::make_unique<librtc::IVideoEncoderFactory>(codecs->encoder))
                                  : nullptr;

    std::unique_ptr<webrtc::VideoDecoderFactory> video_decoder_factory =
        codecs && codecs->decoder ? std::unique_ptr<webrtc::VideoDecoderFactory>(
                                        std::make_unique<librtc::IVideoDecoderFactory>(codecs->decoder))
                                  : nullptr;

    RTCPeerConnection *rtc = new RTCPeerConnection{};
    rtc->resources = PeerConnectionResources::Create();
    auto &resources = *rtc->resources;
    resources.callback_gate = std::make_shared<RtcCallbackGate>();
    resources.threads = RtcThreads::Create();

    resources.pc_factory = webrtc::CreatePeerConnectionFactory(resources.threads->network_thread.get(),
                                                               resources.threads->worker_thread.get(),
                                                               resources.threads->signaling_thread.get(),
                                                               NoAudioDeviceModule::Create(),
                                                               webrtc::CreateBuiltinAudioEncoderFactory(),
                                                               webrtc::CreateBuiltinAudioDecoderFactory(),
                                                               std::move(video_encoder_factory),
                                                               std::move(video_decoder_factory),
                                                               nullptr,
                                                               nullptr,
                                                               nullptr,
                                                               std::move(field_trials));
    if (!resources.pc_factory)
    {
        destroy_peer_connection(rtc);
        return nullptr;
    }

    RTCObserver observer_copy = *observer;
    resources.observer = Observer::Create(&observer_copy, resources.callback_gate, rtc->resources);
    if (!resources.observer)
    {
        destroy_peer_connection(rtc);
        return nullptr;
    }

    webrtc::PeerConnectionDependencies pc_dependencies(resources.observer.get());
    auto ret = resources.pc_factory->CreatePeerConnectionOrError(
        c_peer_connection_config_into_webrtc_rtc_configuration(c_config), std::move(pc_dependencies));
    if (ret.ok())
    {
        resources.pc = ret.MoveValue();
    }
    else
    {
        destroy_peer_connection(rtc);
        return nullptr;
    }

    return rtc;
}

void rtc_add_ice_candidate(void *peer, RTCIceCandidate *icecandidate, AddIceCandidateCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(icecandidate);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads || !icecandidate)
    {
        rtc_error_callback(callback, RTCAddIceCandidateErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCAddIceCandidateErrorPeerConnectionClosed, ctx);
        return;
    }

    auto candidate = c_ice_candidate_into_webrtc_ice_candidate(icecandidate);
    if (!candidate)
    {
        rtc_error_callback(callback, RTCAddIceCandidateErrorInvalidCandidate, ctx);
        return;
    }

    auto resources = rtc->resources;
    resources->threads->signaling_thread->PostTask(
        [resources, operation = std::move(operation), candidate = std::move(candidate), callback, ctx]() mutable
        {
            const bool added = resources->pc && resources->pc->AddIceCandidate(candidate.get());
            if (added)
            {
                callback(RTCAddIceCandidateErrorNone, ctx);
            }
            else
            {
                rtc_error_callback(callback, RTCAddIceCandidateErrorRejected, ctx);
            }
        });
}

void rtc_create_answer(void *peer, CreateDescCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    auto opt = webrtc::PeerConnectionInterface::RTCOfferAnswerOptions();
    auto resources = rtc->resources;
    auto observer = CreateDescObserver::Create(callback, ctx, resources->callback_gate, std::move(operation));
    if (!observer)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorResourceExhausted, ctx);
        return;
    }

    resources->threads->signaling_thread->PostTask(
        [resources, observer = std::move(observer), opt, callback, ctx]()
        {
            if (resources->pc)
            {
                resources->pc->CreateAnswer(observer.get(), opt);
            }
            else
            {
                rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
            }
        });
}

void rtc_create_offer(void *peer, CreateDescCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    auto opt = webrtc::PeerConnectionInterface::RTCOfferAnswerOptions();
    auto resources = rtc->resources;
    auto observer = CreateDescObserver::Create(callback, ctx, resources->callback_gate, std::move(operation));
    if (!observer)
    {
        rtc_error_callback(callback, RTCCreateDescriptionErrorResourceExhausted, ctx);
        return;
    }

    resources->threads->signaling_thread->PostTask(
        [resources, observer = std::move(observer), opt, callback, ctx]()
        {
            if (resources->pc)
            {
                resources->pc->CreateOffer(observer.get(), opt);
            }
            else
            {
                rtc_error_callback(callback, RTCCreateDescriptionErrorPeerConnectionClosed, ctx);
            }
        });
}

void rtc_set_local_description(void *peer, RTCSessionDescription *c_desc, SetDescCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(c_desc);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads || !c_desc)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    auto resources = rtc->resources;
    auto observer = SetDescObserver::Create(callback, ctx, resources->callback_gate, std::move(operation));
    auto desc = c_session_description_into_webrtc_session_description(c_desc);
    if (!observer || !desc)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorInvalidArgument, ctx);
        return;
    }

    resources->threads->signaling_thread->PostTask(
        [resources, observer = std::move(observer), desc = std::move(desc), callback, ctx]() mutable
        {
            if (resources->pc)
            {
                resources->pc->SetLocalDescription(observer.get(), desc.release());
            }
            else
            {
                rtc_error_callback(callback, RTCSetDescriptionErrorPeerConnectionClosed, ctx);
            }
        });
}

void rtc_set_remote_description(void *peer, RTCSessionDescription *c_desc, SetDescCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(c_desc);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads || !c_desc)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorPeerConnectionClosed, ctx);
        return;
    }

    auto resources = rtc->resources;
    auto observer = RemoteSetDescObserver::Create(callback, ctx, resources->callback_gate, std::move(operation));
    auto desc = c_session_description_into_webrtc_session_description(c_desc);
    if (!observer || !desc)
    {
        rtc_error_callback(callback, RTCSetDescriptionErrorInvalidArgument, ctx);
        return;
    }

    resources->threads->signaling_thread->PostTask(
        [resources, observer = std::move(observer), desc = std::move(desc), callback, ctx]() mutable
        {
            if (!resources->pc)
            {
                rtc_error_callback(callback, RTCSetDescriptionErrorPeerConnectionClosed, ctx);
                return;
            }

            auto remote_observer = webrtc::scoped_refptr<webrtc::SetRemoteDescriptionObserverInterface>(observer.get());
            resources->pc->SetRemoteDescription(std::move(desc), std::move(remote_observer));
        });
}

void rtc_add_media_stream_track(void *peer,
                                MediaStreamTrack *track,
                                const char *stream_id,
                                TrackAddCallback callback,
                                void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(track);
    assert(stream_id);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !track || !stream_id)
    {
        rtc_error_callback(callback, RTCTrackAddErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCTrackAddErrorPeerConnectionClosed, ctx);
        return;
    }

    auto *sender_state = media_stream_track_sender(track);
    if (sender_state && sender_state->value.has_value())
    {
        rtc_error_callback(callback, RTCTrackAddErrorAlreadyAttached, ctx);
        return;
    }

    auto resources = rtc->resources;
    const std::string stream = stream_id;
    resources->threads->signaling_thread->PostTask(
        [resources, operation = std::move(operation), track, stream, callback, ctx]() mutable
        {
            webrtc::RTCErrorOr<webrtc::scoped_refptr<webrtc::RtpSenderInterface>> ret;
            if (track->kind == MediaStreamTrackKind::MediaStreamTrackKindVideo)
            {
                if (!track->video_source || !track->label)
                {
                    rtc_error_callback(callback, RTCTrackAddErrorSourceUnavailable, ctx);
                    return;
                }

                auto *video_source = static_cast<IVideoTrackSource *>(track->video_source);
                auto source = webrtc::scoped_refptr<webrtc::VideoTrackSourceInterface>(video_source);
                auto tk = resources->pc_factory->CreateVideoTrack(std::move(source), track->label);
                if (!tk)
                {
                    rtc_error_callback(callback, RTCTrackAddErrorCreateTrackFailed, ctx);
                    return;
                }

                ret = resources->pc->AddTrack(std::move(tk), {stream});
            }
            else
            {
                if (!track->audio_source || !track->label)
                {
                    rtc_error_callback(callback, RTCTrackAddErrorSourceUnavailable, ctx);
                    return;
                }

                auto *audio_source = static_cast<IAudioTrackSource *>(track->audio_source);
                auto tk = resources->pc_factory->CreateAudioTrack(track->label, audio_source);
                if (!tk)
                {
                    rtc_error_callback(callback, RTCTrackAddErrorCreateTrackFailed, ctx);
                    return;
                }

                ret = resources->pc->AddTrack(std::move(tk), {stream});
            }

            if (!ret.ok())
            {
                rtc_error_callback(callback, RTCTrackAddErrorAddTrackFailed, ctx);
                return;
            }

            auto *track_sender = ensure_media_stream_track_sender(track);
            if (!track_sender)
            {
                rtc_error_callback(callback, RTCTrackAddErrorResourceExhausted, ctx);
                return;
            }

            track_sender->value = ret.MoveValue();
            callback(RTCTrackAddErrorNone, ctx);
        });
}

void rtc_remove_media_stream_track(void *peer, MediaStreamTrack *track, TrackRemoveCallback callback, void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(track);
    assert(callback);

    auto *sender_state = media_stream_track_sender(track);
    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !track || !sender_state || !sender_state->value.has_value())
    {
        rtc_error_callback(callback, RTCTrackRemoveErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCTrackRemoveErrorPeerConnectionClosed, ctx);
        return;
    }

    auto resources = rtc->resources;
    resources->threads->signaling_thread->PostTask(
        [resources, operation = std::move(operation), track, callback, ctx]()
        {
            auto *sender_state = media_stream_track_sender(track);
            if (!sender_state || !sender_state->value.has_value())
            {
                rtc_error_callback(callback, RTCTrackRemoveErrorNotAttached, ctx);
                return;
            }

            auto sender = sender_state->value.value();
            auto ret = resources->pc->RemoveTrackOrError(sender);
            if (!ret.ok())
            {
                rtc_error_callback(callback, RTCTrackRemoveErrorRemoveTrackFailed, ctx);
                return;
            }

            sender_state->value.reset();
            callback(RTCTrackRemoveErrorNone, ctx);
        });
}

void rtc_detach_media_stream_track(void *peer, MediaStreamTrack *track)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(track);

    auto *sender_state = media_stream_track_sender(track);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !rtc->resources->threads || !track || !sender_state ||
        !sender_state->value.has_value())
    {
        return;
    }

    auto resources = rtc->resources;
    resources->threads->signaling_thread->BlockingCall(
        [resources, track]()
        {
            auto *sender_state = media_stream_track_sender(track);
            if (!sender_state || !sender_state->value.has_value())
            {
                return;
            }

            if (resources->pc)
            {
                resources->pc->RemoveTrackOrError(sender_state->value.value());
            }

            sender_state->value.reset();
        });
}

void rtc_create_data_channel(void *peer,
                             const char *label,
                             DataChannelOptions *options,
                             DataChannelCallback callback,
                             void *ctx)
{
    auto *rtc = rtc_peer_connection(peer);
    assert(rtc);
    assert(label);
    assert(options);
    assert(callback);

    auto operation = enter_operation(rtc);
    if (!rtc || !rtc->resources || !rtc->resources->pc || !label || !options)
    {
        rtc_error_callback(callback, RTCDataChannelCreateErrorInvalidArgument, ctx);
        return;
    }

    if (!operation)
    {
        rtc_error_callback(callback, RTCDataChannelCreateErrorPeerConnectionClosed, ctx);
        return;
    }

    std::string channel_label(label);
    std::unique_ptr<webrtc::DataChannelInit> init(c_data_channel_options_into_webrtc_data_channel_init(options));
    if (!init)
    {
        rtc_error_callback(callback, RTCDataChannelCreateErrorInvalidOptions, ctx);
        return;
    }

    auto resources = rtc->resources;
    resources->threads->signaling_thread->PostTask(
        [resources,
         operation = std::move(operation),
         channel_label = std::move(channel_label),
         init = std::move(init),
         callback,
         ctx]() mutable
        {
            auto ret = resources->pc->CreateDataChannelOrError(channel_label, init.get());
            if (!ret.ok())
            {
                rtc_error_callback(callback, RTCDataChannelCreateErrorWebRtcFailure, ctx);
                return;
            }

            auto *channel = create_data_channel(std::move(ret.value()), resources);
            if (!channel)
            {
                rtc_error_callback(callback, RTCDataChannelCreateErrorResourceExhausted, ctx);
                return;
            }

            callback(RTCDataChannelCreateErrorNone, channel, ctx);
        });
}
