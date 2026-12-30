// C entry points for the single-program build: the Rust executable links this
// library and runs the engine in its own process modes.
#include <winsock2.h>
#include <windows.h>
#include <roapi.h>
#include "Firewall.h"
#include "Host.h"
#include "Service.h"
#include "media/TimerResolution.h"
#include "media/WgcTrayBridge.h"
#include <atomic>
#include <cstdio>
#include <string>
#include <thread>

namespace {
void perMonitorDpi() { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
}

extern "C" {

int tv_engine_service() { return tv::runService(); }

// The process the service starts in the signed-in user's session (--host).
int tv_engine_host() {
    perMonitorDpi();
    tv::allowHighTimerResolution();
    HANDLE single = CreateMutexW(nullptr, FALSE, L"Global\\TailRemote.Host");
    if (!single) return 1;
    if (GetLastError() == ERROR_ALREADY_EXISTS) { CloseHandle(single); return 0; }
    static std::atomic_bool quitting{false};
    if (HANDLE stop = OpenEventW(SYNCHRONIZE, FALSE, L"Global\\TailRemote.ServiceStop")) {
        std::thread([stop] {
            WaitForSingleObject(stop, INFINITE);
            quitting = true;
            CloseHandle(stop);
        }).detach();
    }
    RoInitialize(RO_INIT_MULTITHREADED);
    std::string err;
    const bool ok = tv::serve(false, quitting, nullptr, nullptr, nullptr, &err);
    if (!ok) OutputDebugStringA(err.c_str());
    RoUninitialize();
    CloseHandle(single);
    return ok ? 0 : 1;
}

// Screen capture for the service host has to run as the signed-in user. Blocks.
void tv_engine_capture() {
    static std::atomic_bool quitting{false};
    tv::runWgcTrayBridgeServer(quitting);
}

int tv_engine_enable() { return tv::installService(); }

int tv_engine_disable() {
    tv::removeFirewallRules();
    return tv::uninstallService();
}

}
