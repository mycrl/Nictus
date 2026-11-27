//
//  diagnostics.h
//  rtc
//

#ifndef LIBRTC_DIAGNOSTICS_H
#define LIBRTC_DIAGNOSTICS_H
#pragma once

// Debug builds route CRT assertion reports to stderr instead of a modal dialog.
// The redirect is installed from DllMain in diagnostics.cpp, so no call site is
// needed; this header only documents the behaviour.

#endif // LIBRTC_DIAGNOSTICS_H
