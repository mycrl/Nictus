#include "rtc.h"
#include "rtc_base/logging.h"

#include <cassert>
#include <memory>
#include <mutex>
#include <string>

namespace
{
class CallbackLogSink final : public webrtc::LogSink
{
  public:
    CallbackLogSink(LoggingHandler handler, LoggingSeverity severity, void *ctx)
        : _handler(handler), _severity(severity), _ctx(ctx)
    {
    }

    void OnLogMessage(const std::string &message) override
    {
        _handler(message.c_str(), "", 0, _severity, _ctx);
    }

    void OnLogMessage(const webrtc::LogLineRef &line) override
    {
        const std::string message(line.message());
        const std::string file(line.filename());
        const auto severity = static_cast<LoggingSeverity>(line.severity());
        _handler(message.c_str(), file.c_str(), line.line(), severity, _ctx);
    }

  private:
    LoggingHandler _handler;
    LoggingSeverity _severity;
    void *_ctx;
};

std::mutex handler_mutex;
std::unique_ptr<CallbackLogSink> handler_sink;
webrtc::LoggingSeverity previous_debug_severity = webrtc::LS_INFO;
} // namespace

void rtc_set_log_handler(LoggingHandler handler, LoggingSeverity min_severity, void *ctx)
{
    assert(handler);
    assert(min_severity >= LoggingSeverityVerbose);
    assert(min_severity <= LoggingSeverityNone);

    std::lock_guard<std::mutex> lock(handler_mutex);
    if (handler_sink)
    {
        webrtc::LogMessage::RemoveLogToStream(handler_sink.get());
    }
    else
    {
        previous_debug_severity = webrtc::LogMessage::GetLogToDebug();
    }

    auto sink = std::make_unique<CallbackLogSink>(handler, min_severity, ctx);
    webrtc::LogMessage::AddLogToStream(sink.get(), static_cast<webrtc::LoggingSeverity>(min_severity));
    webrtc::LogMessage::LogToDebug(webrtc::LS_NONE);
    webrtc::LogMessage::SetLogToStderr(false);
    handler_sink = std::move(sink);
}

void rtc_remove_log_handler()
{
    std::lock_guard<std::mutex> lock(handler_mutex);
    if (!handler_sink)
    {
        return;
    }

    webrtc::LogMessage::RemoveLogToStream(handler_sink.get());
    handler_sink.reset();
    webrtc::LogMessage::LogToDebug(previous_debug_severity);
    webrtc::LogMessage::SetLogToStderr(true);
}
