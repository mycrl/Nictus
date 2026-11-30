use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

use crate::cxx::LoggingSeverity;

unsafe extern "C" fn logging_callback(
    message: *const c_char,
    file: *const c_char,
    line: c_int,
    severity: LoggingSeverity,
    _ctx: *mut c_void,
) {
    if message.is_null() {
        tracing::error!(target: "streaming", "logging callback received a null message");

        return;
    }

    let message = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .trim_end_matches(['\r', '\n'])
        .to_string();

    let file = if !file.is_null() {
        Some(
            unsafe { CStr::from_ptr(file) }
                .to_string_lossy()
                .into_owned(),
        )
    } else {
        None
    };

    let file = file
        .as_deref()
        .filter(|file| !file.is_empty())
        .unwrap_or("");

    match severity {
        LoggingSeverity::LoggingSeverityVerbose => {
            tracing::debug!(target: "streaming", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityInfo => {
            tracing::info!(target: "streaming", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityWarning => {
            tracing::warn!(target: "streaming", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityError => {
            tracing::error!(target: "streaming", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityNone => {}
    }
}

/// Sets the log handler for the WebRTC library.
pub fn set_log_handler() {
    unsafe {
        crate::cxx::rtc_set_log_handler(
            Some(logging_callback),
            LoggingSeverity::LoggingSeverityVerbose,
            ptr::null_mut(),
        );
    }
}

/// Removes the log handler for the WebRTC library.
pub fn remove_log_handler() {
    unsafe {
        crate::cxx::rtc_remove_log_handler();
    }
}
