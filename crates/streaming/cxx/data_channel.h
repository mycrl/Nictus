//
//  data_channel.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_DATA_CHANNEL_H
#define LIBRTC_DATA_CHANNEL_H
#pragma once

#include "api/peer_connection_interface.h"
#include "base.h"
#include "lifecycle.h"
#include "rtc.h"

#include <condition_variable>
#include <mutex>
#include <optional>
#include <thread>
#include <unordered_map>

class PeerConnectionResources;

class IDataChannel : public webrtc::DataChannelObserver, public webrtc::RefCountInterface
{
  public:
    IDataChannel(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel,
                 std::shared_ptr<PeerConnectionResources> resources);
    ~IDataChannel();

    static IDataChannel *From(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel,
                              std::shared_ptr<PeerConnectionResources> resources);
    void Send(uint8_t *buf, int size);
    void OnStateChange();
    void OnMessage(const webrtc::DataBuffer &buffer);
    void OnDataMessage(void *ctx, void (*handler)(void *_ctx, uint8_t *buf, uint64_t size));
    void RemoveOnMessage();
    void Close();
    DataState GetState() const;
    RtcCallbackGate::Scope EnterOperation() const;

    DataState state = DataState::DataStateConnecting;

  private:
    mutable std::mutex _state_mutex;
    std::mutex _lifecycle_mutex;
    std::mutex _callback_mutex;
    std::condition_variable _callback_finished;
    std::optional<void (*)(void *ctx, uint8_t *buf, uint64_t size)> _handler = std::nullopt;

    std::shared_ptr<PeerConnectionResources> _resources;
    webrtc::scoped_refptr<webrtc::DataChannelInterface> _channel;
    bool _is_closed = false;
    bool _registered = false;
    void *_ctx = nullptr;
    std::unordered_map<std::thread::id, size_t> _callback_threads;
};

webrtc::DataChannelInit *c_data_channel_options_into_webrtc_data_channel_init(DataChannelOptions *options);
RTCDataChannel *create_data_channel(webrtc::scoped_refptr<webrtc::DataChannelInterface> channel,
                                    std::shared_ptr<PeerConnectionResources> resources);

#endif // LIBRTC_DATA_CHANNEL_H
