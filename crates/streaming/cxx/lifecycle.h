#ifndef LIBRTC_LIFECYCLE_H
#define LIBRTC_LIFECYCLE_H
#pragma once

#include <condition_variable>
#include <cstddef>
#include <functional>
#include <mutex>
#include <thread>
#include <unordered_map>

class RtcCallbackGate
{
  public:
    class Scope
    {
      public:
        Scope() = default;
        explicit Scope(RtcCallbackGate *gate);
        Scope(const Scope &) = delete;
        Scope &operator=(const Scope &) = delete;
        Scope(Scope &&other) noexcept;
        Scope &operator=(Scope &&other) noexcept;
        ~Scope();

        explicit operator bool() const
        {
            return _gate != nullptr;
        }

      private:
        void Reset();
        RtcCallbackGate *_gate = nullptr;
    };

    Scope Enter();
    void Close();
    void CloseAndWait();
    void WaitForActive();
    bool IsClosed() const;

  private:
    friend class Scope;

    void Leave();

    mutable std::mutex _mutex;
    std::condition_variable _finished;
    std::unordered_map<std::thread::id, size_t> _active_by_thread;
    size_t _active_callbacks = 0;
    bool _closed = false;
};

void run_deferred_cleanup(std::function<void()> task);
void wait_for_deferred_cleanup();

#endif // LIBRTC_LIFECYCLE_H
