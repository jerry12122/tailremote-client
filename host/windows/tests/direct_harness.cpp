// The Direct Network listener (HTTPS + sign-in + API) on loopback only, for
// end-to-end tests. No service, firewall rule, capture or saved settings.
// Usage: direct_harness <password>   prints "<port> <fingerprint>", runs until stdin closes.
#include <winsock2.h>
#include "HostInternal.h"
#include <cstdio>
#include <thread>

int main(int argc, char** argv) {
    using namespace tv;
    using namespace tv::host_detail;
    if (argc < 2) return 2;
    HostState state;
    state.directCfg.enabled = true;
    state.directCfg.token = "A3K9M7";
    state.directCfg.allowFiles = true;
    state.directCfg.allowTerminal = true;
    std::string err;
    if (!setHostPassword(state.directCfg, argv[1], &err)) {
        std::fprintf(stderr, "%s\n", err.c_str());
        return 2;
    }
    bool created = false;
    auto identity = tlsIdentity(state.directCfg, created);
    http::Server server;
    if (!identity || !server.wsaOk()) return 1;
    state.local = [](const Req&) { return false; };
    registerDirectAuth(server, state);
    registerRemoteRoutes(server, state);
    server.Get("/api/status", [](const Req&, Res& res) { replyEmpty(res, 200); });
    const int port = server.bind_to_any_port("127.0.0.1");
    if (port <= 0) return 1;
    server.use_tls(identity);
    std::thread listener([&] { server.listen_after_bind(); });
    std::printf("%d %s\n", port, tlsFingerprint(state.directCfg).c_str());
    std::fflush(stdout);
    while (std::getchar() != EOF) {}
    server.stop();
    listener.join();
    return 0;
}
