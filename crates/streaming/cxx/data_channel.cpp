//
//  data_channel.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "base.h"
#include "data_channel.h"
#include "lifecycle.h"
#include "peer_connection_resources.h"

#include <algorithm>
#include <cassert>

namespace
{
IDataChannel *data_channel_impl(RTCDataChannel *channel)
{
    return channel ? static_cast<IDataChannel *>(channel->channel) : nullptr;
}
} // namespace

void rtc_free_data_channel(RTCDataChannel *channel)
{
    if (!channel)
    {
        return;
    }

    auto *impl = data_channel_impl(channel);
    if (impl)
    {
        impl->Release();
        channel->channel = nullptr;
    }

    free_c_str(channel->label);
    free_ptr(channel);
}

IDataChannel::IDataChannel(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel,
                           std::shared_ptr<PeerConnectionResources> resources)
    : _channel(data_channel), _resources(std::move(resources))
{
}

IDataChannel::~IDataChannel()
{
    // Always wait for in-flight message callbacks before Rust releases the
    // callback context. A closed callback gate prevents new callbacks, but it
    // does not make an already-running callback safe to race with destruction.
    RemoveOnMessage();
    Close();
}

IDataChannel *IDataChannel::From(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel,
                                 std::shared_ptr<PeerConnectionResources> resources)
{
    if (!data_channel || !resources || !resources->callback_gate)
    {
        return nullptr;
    }

    auto *channel = new webrtc::RefCountedObject<IDataChannel>(data_channel, std::move(resources));
    channel->AddRef();
    return channel;
}

void IDataChannel::Send(uint8_t *buf, int size)
{
    if (!buf || size <= 0)
    {
        return;
    }

    {
        std::lock_guard<std::mutex> lock(_state_mutex);
        if ((_resources && _resources->callback_gate && _resources->callback_gate->IsClosed()) || _is_closed ||
            state != DataState::DataStateOpen)
        {
            return;
        }
    }

    _channel->Send(webrtc::DataBuffer(webrtc::CopyOnWriteBuffer(buf, size), true));
}

void IDataChannel::OnStateChange()
{
    std::lock_guard<std::mutex> lock(_state_mutex);
    if (_resources && _resources->callback_gate && _resources->callback_gate->IsClosed())
    {
        state = DataState::DataStateClosed;
        _is_closed = true;
        return;
    }

    state = (DataState)_channel->state();
}

void IDataChannel::OnMessage(const webrtc::DataBuffer &buffer)
{
    RtcCallbackGate::Scope connection_callback;
    if (_resources && _resources->callback_gate)
    {
        connection_callback = _resources->callback_gate->Enter();
        if (!connection_callback)
        {
            return;
        }
    }

    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        if ((_resources && _resources->callback_gate && _resources->callback_gate->IsClosed()) || !_handler.has_value())
        {
            return;
        }

        ++_callback_threads[std::this_thread::get_id()];
    }

    auto data = buffer.data.data();
    auto size = buffer.data.size();
    if (size != 0)
    {
        webrtc::scoped_refptr<IDataChannel> self(this);
        void (*handler)(void *, uint8_t *, uint64_t) = nullptr;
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
            handler(ctx, (uint8_t *)data, size);
        }
    }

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

void IDataChannel::OnDataMessage(void *ctx, void (*handler)(void *_ctx, uint8_t *buf, uint64_t size))
{
    if (!handler)
    {
        return;
    }

    std::lock_guard<std::mutex> lifecycle_lock(_lifecycle_mutex);
    if (_resources && _resources->callback_gate && _resources->callback_gate->IsClosed())
    {
        return;
    }

    {
        std::lock_guard<std::mutex> state_lock(_state_mutex);
        if (_is_closed)
        {
            return;
        }
    }
    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        _handler = handler;
        _ctx = ctx;
    }
    if (!_registered)
    {
        _channel->RegisterObserver(this);
        _registered = true;
    }
}

void IDataChannel::RemoveOnMessage()
{
    std::lock_guard<std::mutex> lifecycle_lock(_lifecycle_mutex);
    {
        std::lock_guard<std::mutex> lock(_callback_mutex);
        _handler = std::nullopt;
        _ctx = nullptr;
    }

    if (_registered && _channel)
    {
        if (!_resources || !_resources->callback_gate || !_resources->callback_gate->IsClosed())
        {
            _channel->UnregisterObserver();
        }

        _registered = false;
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

void IDataChannel::Close()
{
    {
        std::lock_guard<std::mutex> lock(_state_mutex);
        if (_is_closed)
        {
            return;
        }

        _is_closed = true;
    }

    if (!_resources || !_resources->callback_gate || !_resources->callback_gate->IsClosed())
    {
        _channel->Close();
    }
}

DataState IDataChannel::GetState() const
{
    std::lock_guard<std::mutex> lock(_state_mutex);
    if (_resources && _resources->callback_gate && _resources->callback_gate->IsClosed())
    {
        return DataState::DataStateClosed;
    }

    return state;
}

RtcCallbackGate::Scope IDataChannel::EnterOperation() const
{
    if (!_resources || !_resources->callback_gate)
    {
        return {};
    }

    return _resources->callback_gate->Enter();
}

webrtc::DataChannelInit *c_data_channel_options_into_webrtc_data_channel_init(DataChannelOptions *options)
{
    if (!options)
    {
        return nullptr;
    }

    webrtc::DataChannelInit *init = new webrtc::DataChannelInit();
    if (options->protocol)
    {
        init->protocol = std::string(options->protocol);
    }

    init->reliable = options->reliable;
    init->ordered = options->ordered;
    init->negotiated = options->negotiated;
    if (options->negotiated)
    {
        if (options->id < 0 || options->id > 65534)
        {
            delete init;
            return nullptr;
        }

        init->id = options->id;
    }

    if (options->max_retransmit_time)
    {
        init->maxRetransmitTime = static_cast<int>(std::min<uint64_t>(options->max_retransmit_time, 65535));
    }
    else if (options->max_retransmits)
    {
        init->maxRetransmits = static_cast<int>(std::min<uint64_t>(options->max_retransmits, 65535));
    }

    switch (options->priority)
    {
    case PriorityVeryLow:
        init->priority = webrtc::PriorityValue(webrtc::Priority::kVeryLow);
        break;
    case PriorityLow:
        init->priority = webrtc::PriorityValue(webrtc::Priority::kLow);
        break;
    case PriorityMedium:
        init->priority = webrtc::PriorityValue(webrtc::Priority::kMedium);
        break;
    case PriorityHigh:
        init->priority = webrtc::PriorityValue(webrtc::Priority::kHigh);
        break;
    default:
        break;
    }

    return init;
}

RTCDataChannel *create_data_channel(webrtc::scoped_refptr<webrtc::DataChannelInterface> data_channel,
                                    std::shared_ptr<PeerConnectionResources> resources)
{
    if (!data_channel)
    {
        return nullptr;
    }

    RTCDataChannel *channel = new RTCDataChannel{};
    channel->channel = IDataChannel::From(data_channel, std::move(resources));
    if (!channel->channel)
    {
        free_ptr(channel);
        return nullptr;
    }

    auto label = data_channel->label();
    channel->label = copy_c_str(label);
    if (!channel->label)
    {
        rtc_free_data_channel(channel);
        return nullptr;
    }

    return channel;
}

void rtc_send_data_channel_msg(RTCDataChannel *channel, uint8_t *buf, int size)
{
    assert(channel);
    assert(size >= 0);
    assert(buf || size == 0);
    auto *impl = data_channel_impl(channel);
    if (!impl)
    {
        return;
    }

    auto operation = impl->EnterOperation();
    if (!operation)
    {
        return;
    }

    impl->Send(buf, size);
}

void rtc_set_data_channel_msg_h(RTCDataChannel *channel,
                                void (*handler)(void *ctx, uint8_t *buf, uint64_t size),
                                void *ctx)
{
    assert(channel);
    assert(handler);
    auto *impl = data_channel_impl(channel);
    if (!impl)
    {
        return;
    }

    auto operation = impl->EnterOperation();
    if (!operation)
    {
        return;
    }

    impl->OnDataMessage(ctx, handler);
}

void rtc_remove_data_channel_msg_h(RTCDataChannel *channel)
{
    assert(channel);
    auto *impl = data_channel_impl(channel);
    if (!impl)
    {
        return;
    }

    // This is cleanup, not a peer-connection operation. It must run even when
    // the callback gate is already closed so RemoveOnMessage can wait for any
    // callback that entered before closure.
    impl->RemoveOnMessage();
}

DataState rtc_get_data_channel_state(RTCDataChannel *channel)
{
    assert(channel);
    auto *impl = data_channel_impl(channel);
    if (!impl)
    {
        return DataStateClosed;
    }

    auto operation = impl->EnterOperation();
    if (!operation)
    {
        return DataStateClosed;
    }

    return impl->GetState();
}
