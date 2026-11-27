#include "lifecycle.h"

namespace
{
std::mutex deferred_mutex;
std::condition_variable deferred_finished;
size_t deferred_tasks = 0;
} // namespace

RtcCallbackGate::Scope::Scope(RtcCallbackGate *gate) : _gate(gate)
{
}

RtcCallbackGate::Scope::Scope(Scope &&other) noexcept : _gate(other._gate)
{
    other._gate = nullptr;
}

RtcCallbackGate::Scope &RtcCallbackGate::Scope::operator=(Scope &&other) noexcept
{
    if (this != &other)
    {
        Reset();
        _gate = other._gate;
        other._gate = nullptr;
    }

    return *this;
}

RtcCallbackGate::Scope::~Scope()
{
    Reset();
}

void RtcCallbackGate::Scope::Reset()
{
    if (_gate)
    {
        _gate->Leave();
        _gate = nullptr;
    }
}

RtcCallbackGate::Scope RtcCallbackGate::Enter()
{
    std::lock_guard<std::mutex> lock(_mutex);
    if (_closed)
    {
        return {};
    }

    ++_active_callbacks;
    ++_active_by_thread[std::this_thread::get_id()];
    return Scope(this);
}

void RtcCallbackGate::Close()
{
    std::lock_guard<std::mutex> lock(_mutex);
    _closed = true;
}

void RtcCallbackGate::CloseAndWait()
{
    std::unique_lock<std::mutex> lock(_mutex);
    _closed = true;
    _finished.wait(lock,
                   [this]()
                   {
                       return _active_callbacks == 0;
                   });
}

void RtcCallbackGate::WaitForActive()
{
    std::unique_lock<std::mutex> lock(_mutex);
    _finished.wait(lock,
                   [this]()
                   {
                       return _active_callbacks == 0;
                   });
}

bool RtcCallbackGate::IsClosed() const
{
    std::lock_guard<std::mutex> lock(_mutex);
    return _closed;
}

void RtcCallbackGate::Leave()
{
    std::lock_guard<std::mutex> lock(_mutex);
    if (_active_callbacks == 0)
    {
        return;
    }

    --_active_callbacks;
    auto it = _active_by_thread.find(std::this_thread::get_id());
    if (it != _active_by_thread.end() && --it->second == 0)
    {
        _active_by_thread.erase(it);
    }

    if (_active_callbacks == 0)
    {
        _finished.notify_all();
    }
}

void run_deferred_cleanup(std::function<void()> task)
{
    {
        std::lock_guard<std::mutex> lock(deferred_mutex);
        ++deferred_tasks;
    }

    std::thread(
        [task = std::move(task)]() mutable
        {
            task();
            std::lock_guard<std::mutex> lock(deferred_mutex);
            if (--deferred_tasks == 0)
            {
                deferred_finished.notify_all();
            }
        })
        .detach();
}

void wait_for_deferred_cleanup()
{
    std::unique_lock<std::mutex> lock(deferred_mutex);
    deferred_finished.wait(lock,
                           []()
                           {
                               return deferred_tasks == 0;
                           });
}
