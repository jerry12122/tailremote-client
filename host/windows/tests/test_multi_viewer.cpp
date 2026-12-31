// Several viewers on one host, through the real Direct session routes.
#include <winsock2.h>
#include <ws2tcpip.h>
#include "HostInternal.h"
#include <cstdio>
#include <string>
#include <thread>
#include <utility>
#include <vector>

namespace tv {
struct SessionBitrateTestAccess {
    static void connect(Session& s) { s.connected_.store(true); }
};
}
using namespace tv;
using namespace tv::host_detail;

#define CHECK(cond)                                                              \
    do {                                                                         \
        if (!(cond)) {                                                           \
            std::fprintf(stderr, "FAIL: %s (%s:%d)\n", #cond, __FILE__, __LINE__); \
            std::fflush(stderr);                                                 \
            std::_Exit(1);                                                       \
        }                                                                        \
    } while (0)

namespace {
struct HttpReply { int status = 0; std::string body; };

HttpReply request(int port, const std::string& method, const std::string& path,
                  const std::string& cookie, const std::string& body = {}) {
    HttpReply out;
    SOCKET fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_port = htons(static_cast<uint16_t>(port));
    inet_pton(AF_INET, "127.0.0.1", &addr.sin_addr);
    CHECK(connect(fd, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) == 0);
    std::string req = method + " " + path + " HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nCookie: " +
                      cookie + "\r\nContent-Length: " + std::to_string(body.size()) + "\r\n\r\n" + body;
    for (size_t sent = 0; sent < req.size();) {
        const int n = send(fd, req.data() + sent, static_cast<int>(req.size() - sent), 0);
        CHECK(n > 0);
        sent += static_cast<size_t>(n);
    }
    std::string raw;
    char buf[4096];
    for (int n; (n = recv(fd, buf, sizeof(buf), 0)) > 0;) raw.append(buf, static_cast<size_t>(n));
    closesocket(fd);
    const size_t sep = raw.find("\r\n\r\n");
    if (sep == std::string::npos) return out;
    out.status = std::atoi(raw.c_str() + raw.find(' ') + 1);
    out.body = raw.substr(sep + 4);
    return out;
}

const char* kOffer =
    "v=0\\r\\no=- 1 2 IN IP4 127.0.0.1\\r\\ns=-\\r\\nt=0 0\\r\\na=group:BUNDLE 0 1\\r\\n"
    "m=video 9 UDP/TLS/RTP/SAVPF 104\\r\\nc=IN IP4 0.0.0.0\\r\\na=ice-ufrag:remufrag\\r\\n"
    "a=ice-pwd:remotepassword1234567890\\r\\na=fingerprint:sha-256 AA:BB:CC\\r\\na=setup:actpass\\r\\n"
    "a=mid:0\\r\\na=recvonly\\r\\na=rtcp-mux\\r\\na=rtpmap:104 H264/90000\\r\\n"
    "a=fmtp:104 packetization-mode=1;profile-level-id=640032\\r\\n"
    "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\\r\\nc=IN IP4 0.0.0.0\\r\\na=mid:1\\r\\n"
    "a=sctp-port:5000\\r\\n";
}

int main() {
    HostState state;
    state.test = true;
    state.directCfg.enabled = true;
    state.local = [](const Req&) { return false; };
    state.available = [] {
        Display d{};
        d.id = "fake";
        d.name = L"\\\\.\\TAILREMOTE_TEST";
        d.bounds = RECT{0, 0, 640, 360};
        d.primary = true;
        return std::vector<Display>{d};
    };
    http::Server server;
    CHECK(server.wsaOk());
    const int port = server.bind_to_any_port("127.0.0.1");
    CHECK(port > 0);
    registerSessionRoutes(server, true, state);
    std::thread listener([&] { server.listen_after_bind(); });
    const std::string cookie = "tr_direct=" + state.authSessions.issue();

    auto offer = [&](const std::string& clientId) {
        return request(port, "POST", "/api/offer", cookie,
                       "{\"displayID\":\"fake\",\"fps\":60,\"clientId\":\"" + clientId +
                       "\",\"sdp\":\"" + kOffer + "\"}");
    };
    auto join = [&](const std::string& clientId) {
        const auto r = offer(clientId);
        if (r.status != 200) std::fprintf(stderr, "offer %d %s\n", r.status, r.body.c_str());
        CHECK(r.status == 200);
        auto doc = JsonDoc::parse(r.body);
        return std::string(doc.root().str("sessionID"));
    };

    // Two devices stay connected together.
    const std::string a = join("device-aaaa");
    const std::string b = join("device-bbbb");
    CHECK(state.sessions.size() == 2);
    CHECK(state.sessions.contains(a) && state.sessions.contains(b));

    // Nobody is counted before their media connects; tabs of one device count once.
    CHECK(otherDevices(state.sessions, a, "device-aaaa") == 0);
    const std::string b2 = join("device-bbbb");
    for (auto& [id, active] : state.sessions) SessionBitrateTestAccess::connect(*active.session);
    CHECK(otherDevices(state.sessions, a, "device-aaaa") == 1);
    CHECK(otherDevices(state.sessions, b, "device-bbbb") == 1);

    // Full: the newcomer is refused and everyone already here stays.
    std::vector<std::string> ids{a, b, b2};
    for (int i = 0; state.sessions.size() < kMaxSessions; ++i) ids.push_back(join("device-" + std::to_string(i) + "000"));
    const auto refused = offer("device-late");
    CHECK(refused.status == 429);
    CHECK(refused.body.find("session-limit") != std::string::npos);
    CHECK(state.sessions.size() == kMaxSessions);
    for (const auto& id : ids) CHECK(state.sessions.contains(id));

    // One viewer leaving frees one place and does not touch the others.
    CHECK(request(port, "DELETE", "/api/sessions/" + b, cookie).status == 200);
    CHECK(state.sessions.size() == kMaxSessions - 1);
    CHECK(state.sessions.contains(a) && state.sessions.contains(b2));
    CHECK(offer("device-late").status == 200);

    server.stop();
    listener.join();
    state.sessions.clear();
    std::puts("PASS test_multi_viewer");
    return 0;
}
