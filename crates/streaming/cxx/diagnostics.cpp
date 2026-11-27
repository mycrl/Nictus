//
//  diagnostics.cpp
//  rtc
//
//  Keeps debug-build assertion failures on stderr. The default Windows CRT
//  behaviour opens a modal dialog, which stalls automated runs and test
//  harnesses with no way to see the message. The redirect is installed when the
//  library loads.
//

#include "diagnostics.h"

#if defined(WIN32) && defined(DEBUG)

#include <windows.h>

#include <crtdbg.h>
#include <cstdlib>

namespace
{

// Sends every assertion, error, and warning to stderr instead of a dialog.
void install_crt_reporting()
{
    // Route the CRT's own error messages to stderr.
    _set_error_mode(_OUT_TO_STDERR);

    // Assertions become a stderr message followed by abort().
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE | _CRTDBG_MODE_DEBUG);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);

    _CrtSetReportMode(_CRT_ERROR, _CRTDBG_MODE_FILE | _CRTDBG_MODE_DEBUG);
    _CrtSetReportFile(_CRT_ERROR, _CRTDBG_FILE_STDERR);

    _CrtSetReportMode(_CRT_WARN, _CRTDBG_MODE_FILE | _CRTDBG_MODE_DEBUG);
    _CrtSetReportFile(_CRT_WARN, _CRTDBG_FILE_STDERR);
}

} // namespace

// The CRT state belongs to this DLL because librtc links it statically, so the
// redirect has to be installed from inside the module.
BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved)
{
    (void)instance;
    (void)reserved;

    if (reason == DLL_PROCESS_ATTACH)
    {
        install_crt_reporting();
    }

    return TRUE;
}

#endif // defined(WIN32) && defined(DEBUG)
