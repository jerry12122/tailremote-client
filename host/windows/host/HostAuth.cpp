#include <winsock2.h>
#include "HostInternal.h"
#include "WinFs.h"
#include <iphlpapi.h>
#include <tlhelp32.h>
#include <winsvc.h>
#include <algorithm>
#include <cctype>
#include <vector>

namespace tv::host_detail {
using Clock = std::chrono::steady_clock;

static std::string trim(std::string s) {
    auto start = s.find_first_not_of(" \t\r\n");
    if (start == std::string::npos) return {};
    return s.substr(start, s.find_last_not_of(" \t\r\n") - start + 1);
}
static std::string toLowerCopy(std::string s) {
    for (auto& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}
std::string peerIP(const Req& req) {
    auto chain = req.get_header_value("X-Forwarded-For");
    auto pos = chain.find_last_of(',');
    if (pos != std::string::npos) chain.erase(0, pos + 1);
    return trim(chain);
}
std::string directPeerIP(const Req& req) {
    return req.remote_addr.empty() ? "unknown" : req.remote_addr;
}
static bool extractDirectCookie(const Req& req, std::string& out) {
    if (!req.has_header("Cookie")) return false;
    std::string header = req.get_header_value("Cookie");
    size_t pos = 0;
    while (pos <= header.size()) {
        size_t semi = header.find(';', pos);
        std::string part = trim(header.substr(pos, semi == std::string::npos ? std::string::npos : semi - pos));
        auto eq = part.find('=');
        if (eq != std::string::npos && part.substr(0, eq) == "tr_direct") {
            out = part.substr(eq + 1);
            return true;
        }
        if (semi == std::string::npos) break;
        pos = semi + 1;
    }
    return false;
}
bool isSignedIn(const Req& req, HostState& state) {
    std::string val;
    return extractDirectCookie(req, val) && state.authSessions.valid(val);
}

namespace {
void replyAuthError(Res& res, std::string_view msg, int status, int retryAfter = 0) {
    if (retryAfter > 0) res.set_header("Retry-After", std::to_string(retryAfter));
    auto doc = MutJsonDoc::object();
    doc.root().set("error", msg).set("authRequired", true);
    reply(res, doc, status);
}
constexpr size_t kMaxTrackedAuthPeers = 256;

int rateLimitRetryAfterLocked(AuthFailures& authFailures, const std::string& peer, Clock::time_point now) {
    constexpr auto kWindow = std::chrono::seconds(60);
    // Cap across all peers, so rotating source addresses can't buy more guesses or PBKDF2 time.
    constexpr size_t kMaxTotal = 60;
    size_t total = 0, mine = 0;
    auto oldest = now, oldestMine = now;
    for (const auto& [name, list] : authFailures.byPeer) {
        for (const auto& t : list) {
            if (now - t >= kWindow) continue;
            ++total;
            if (t < oldest) oldest = t;
            if (name != peer) continue;
            ++mine;
            if (t < oldestMine) oldestMine = t;
        }
    }
    if (mine >= 5) oldest = oldestMine;
    else if (total < kMaxTotal) return 0;
    auto elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(now - oldest).count();
    long long remSec = (60000 - elapsedMs + 999) / 1000;
    if (remSec < 1) remSec = 1;
    if (remSec > 60) remSec = 60;
    return static_cast<int>(remSec);
}
void recordAuthFailureLocked(AuthFailures& authFailures, const std::string& peer, Clock::time_point now) {
    constexpr auto kWindow = std::chrono::seconds(60);
    auto it = authFailures.byPeer.find(peer);
    if (it == authFailures.byPeer.end() && authFailures.byPeer.size() >= kMaxTrackedAuthPeers) {
        for (auto cur = authFailures.byPeer.begin(); cur != authFailures.byPeer.end();) {
            std::erase_if(cur->second, [&](const auto& t) { return now - t >= kWindow; });
            if (cur->second.empty()) cur = authFailures.byPeer.erase(cur);
            else ++cur;
        }
        if (authFailures.byPeer.size() >= kMaxTrackedAuthPeers) {
            auto oldestIt = authFailures.byPeer.begin();
            for (auto cur = authFailures.byPeer.begin(); cur != authFailures.byPeer.end(); ++cur) {
                if (cur->second.back() < oldestIt->second.back()) {
                    oldestIt = cur;
                }
            }
            authFailures.byPeer.erase(oldestIt);
        }
    }
    auto& list = authFailures.byPeer[peer];
    std::erase_if(list, [&](const auto& t) { return now - t >= kWindow; });
    list.push_back(now);
}
void clearAuthFailuresLocked(AuthFailures& authFailures, const std::string& peer) {
    authFailures.byPeer.erase(peer);
}
bool originMatches(const std::string& actual, const std::string& expected) {
    return !actual.empty() && toLowerCopy(actual) == toLowerCopy(expected);
}
std::string makeDirectCookie(const std::string& token, bool secure) {
    std::string c = "tr_direct=" + token + "; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000";
    if (secure) c += "; Secure";
    return c;
}
std::string makeClearDirectCookie(bool secure) {
    std::string c = "tr_direct=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0";
    if (secure) c += "; Secure";
    return c;
}
bool isLoopbackPeerSystemTailscaled(int clientPort, int serverPort) {
    if (clientPort <= 0 || clientPort > 65535 || serverPort <= 0 || serverPort > 65535) return false;
    ULONG size = 0;
    if (GetExtendedTcpTable(nullptr, &size, FALSE, AF_INET, TCP_TABLE_OWNER_PID_CONNECTIONS, 0) !=
            ERROR_INSUFFICIENT_BUFFER ||
        size == 0) {
        return false;
    }
    std::vector<BYTE> buf(size);
    if (GetExtendedTcpTable(buf.data(), &size, FALSE, AF_INET, TCP_TABLE_OWNER_PID_CONNECTIONS, 0) != NO_ERROR) {
        return false;
    }
    const auto* table = reinterpret_cast<const MIB_TCPTABLE_OWNER_PID*>(buf.data());
    const DWORD loopbackNet = htonl(INADDR_LOOPBACK);
    const u_short clientPortNet = htons(static_cast<u_short>(clientPort));
    const u_short serverPortNet = htons(static_cast<u_short>(serverPort));
    DWORD peerPid = 0;
    for (DWORD i = 0; i < table->dwNumEntries; ++i) {
        const auto& row = table->table[i];
        if (row.dwLocalAddr == loopbackNet && row.dwRemoteAddr == loopbackNet &&
            static_cast<u_short>(row.dwLocalPort) == clientPortNet &&
            static_cast<u_short>(row.dwRemotePort) == serverPortNet) {
            peerPid = row.dwOwningPid;
            break;
        }
    }
    if (peerPid == 0) return false;

    // Query SCM for the running Tailscale service PID first.
    DWORD servicePid = 0;
    if (SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT)) {
        if (SC_HANDLE svc = OpenServiceW(scm, L"Tailscale", SERVICE_QUERY_STATUS)) {
            SERVICE_STATUS_PROCESS ssp{};
            DWORD needed = 0;
            if (QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, reinterpret_cast<LPBYTE>(&ssp),
                                     sizeof(ssp), &needed) &&
                ssp.dwCurrentState == SERVICE_RUNNING && ssp.dwProcessId != 0) {
                servicePid = ssp.dwProcessId;
            }
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
    }
    if (servicePid != 0 && servicePid == peerPid) return true;

    HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, peerPid);
    if (!proc) {
        // Match LocalSystem tailscaled.exe child workers of the SCM service PID.
        if (GetLastError() != ERROR_ACCESS_DENIED || servicePid == 0) return false;
        HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if (snap == INVALID_HANDLE_VALUE) return false;
        PROCESSENTRY32W pe{};
        pe.dwSize = sizeof(pe);
        bool matchedSubproc = false;
        if (Process32FirstW(snap, &pe)) {
            do {
                if (pe.th32ProcessID == peerPid) {
                    matchedSubproc = (pe.th32ParentProcessID == servicePid &&
                                      _wcsicmp(pe.szExeFile, L"tailscaled.exe") == 0);
                    break;
                }
            } while (Process32NextW(snap, &pe));
        }
        CloseHandle(snap);
        return matchedSubproc;
    }
    wchar_t imgBuf[MAX_PATH]{};
    DWORD imgLen = ARRAYSIZE(imgBuf);
    bool imageOk = false;
    if (QueryFullProcessImageNameW(proc, 0, imgBuf, &imgLen)) {
        auto imgName = fs::filename(std::wstring_view(imgBuf, imgLen));
        imageOk = (_wcsicmp(imgName.c_str(), L"tailscaled.exe") == 0);
    }
    bool isSystem = false;
    if (imageOk) {
        HANDLE tok = nullptr;
        if (OpenProcessToken(proc, TOKEN_QUERY, &tok)) {
            DWORD tokSize = 0;
            GetTokenInformation(tok, TokenUser, nullptr, 0, &tokSize);
            if (tokSize > 0) {
                std::vector<BYTE> tokBuf(tokSize);
                if (GetTokenInformation(tok, TokenUser, tokBuf.data(), tokSize, &tokSize)) {
                    const auto* user = reinterpret_cast<const TOKEN_USER*>(tokBuf.data());
                    isSystem = user->User.Sid && IsWellKnownSid(user->User.Sid, WinLocalSystemSid);
                }
            }
            CloseHandle(tok);
        }
    }
    CloseHandle(proc);
    return imageOk && isSystem;
}

bool checkBodyLimit(const Req& r, Res& res) {
    if (r.method == "GET" || r.method == "HEAD" || r.path == "/api/files/upload" || r.path == "/api/fs/write") return true;
    if (r.has_header("Transfer-Encoding") && !trim(r.get_header_value("Transfer-Encoding")).empty()) {
        replyError(res, "Chunked transfer encoding is not supported on this endpoint", 411);
        return false;
    }
    const size_t limit = r.path == "/api/clipboard" ? (4 * 1024 * 1024) : (512 * 1024);
    if (r.contentLength > limit) {
        replyError(res, "Request body too large", 413);
        return false;
    }
    return true;
}

enum class DirectAuthResult { Wrong, Ok, RateLimited };

// On success sessionOut is a fresh session token for the cookie.
DirectAuthResult attemptDirectTokenAuth(HostState& state, const std::string& peer,
                                        const std::string& candidate, int& retryAfterOut,
                                        std::string& sessionOut) {
    const auto now = Clock::now();
    DirectConfig cfg;
    {
        std::lock_guard lock(state.mutex);
        retryAfterOut = rateLimitRetryAfterLocked(state.authFailures, peer, now);
        if (retryAfterOut > 0) return DirectAuthResult::RateLimited;
        cfg = state.directCfg;
        // Count the attempt before the slow hash so parallel guesses can't outrun the limit.
        recordAuthFailureLocked(state.authFailures, peer, now);
    }
    if (!credentialMatches(cfg, candidate)) return DirectAuthResult::Wrong;
    std::lock_guard lock(state.mutex);
    clearAuthFailuresLocked(state.authFailures, peer);
    sessionOut = state.authSessions.issue();
    return sessionOut.empty() ? DirectAuthResult::Wrong : DirectAuthResult::Ok;
}

bool hasCredential(const DirectConfig& cfg) { return !cfg.token.empty() || !cfg.passwordHash.empty(); }

void registerAuthRoute(http::Server& srv, HostState& state, bool viaProxy) {
    srv.Post("/api/auth", [&state, viaProxy](const Req& r, Res& res) {
        const std::string peer = viaProxy ? peerIP(r) : directPeerIP(r);
        auto bodyDoc = JsonDoc::parse(r.body);
        auto body = bodyDoc.root();
        if (!body.isObject() || !body["token"].isString()) {
            replyAuthError(res, "Enter the password to connect.", 400);
            return;
        }
        int retryAfter = 0;
        std::string session;
        std::string candidate = body.str("token");
        {
            std::lock_guard lock(state.mutex);
            // Passcodes tolerate stray whitespace; a password is taken as typed.
            if (state.directCfg.passwordHash.empty()) candidate = trim(candidate);
        }
        const auto outcome = attemptDirectTokenAuth(state, peer, candidate, retryAfter, session);
        if (outcome == DirectAuthResult::RateLimited) {
            replyAuthError(res, "Too many failed attempts. Try again in a minute.", 429, retryAfter);
            return;
        }
        if (outcome == DirectAuthResult::Wrong) {
            replyAuthError(res, "Incorrect password.", 401);
            return;
        }
        res.set_header("Set-Cookie", makeDirectCookie(session, true));
        auto okDoc = MutJsonDoc::object();
        okDoc.root().set("ok", true);
        reply(res, okDoc, 200);
    });
}
} // namespace

void registerTailnetAuth(http::Server& server, HostState& state) {
    server.set_pre_routing_handler([&state](const Req& r, Res& res) {
        bool hostLocal = state.local(r);
        auto host = r.get_header_value("Host");
        bool allowed = hostLocal;
        if (!allowed && !state.test && !r.has_header("Tailscale-Funnel-Request")) {
            const bool proxyOk = state.tailscaleProxyVerifier
                ? state.tailscaleProxyVerifier(r.remote_port, state.port)
                : isLoopbackPeerSystemTailscaled(r.remote_port, state.port);
            if (proxyOk) {
                std::lock_guard lock(state.mutex);
                if (host == state.net.authority && !host.empty()) {
                    auto ip = peerIP(r);
                    if (!ip.empty()) {
                        if (std::find(state.net.selfIps.begin(), state.net.selfIps.end(), ip) != state.net.selfIps.end()) {
                            allowed = true;
                        } else {
                            for (const auto& p : state.net.peers)
                                if (std::find(p.ips.begin(), p.ips.end(), ip) != p.ips.end()) {allowed = true; break;}
                        }
                    }
                }
            }
        }
        if (!allowed || r.has_header("Tailscale-Funnel-Request") ||
            (r.method != "GET" && r.method != "HEAD" && r.get_header_value("Origin") != (hostLocal ? "http://" : "https://") + host)) {
            replyError(res, "Private same-origin connection required", 403);
            return http::Server::HandlerResponse::Handled;
        }
        // Tailscale identity alone is not enough for the API. The exceptions are
        // what hosts ask each other (discovery, wake, switching direction).
        if (!hostLocal && r.path.starts_with("/api/") && r.path != "/api/auth" && r.path != "/api/device" &&
            r.path != "/api/wake" && r.path != "/api/control-state") {
            std::lock_guard lock(state.mutex);
            if (hasCredential(state.directCfg) && !isSignedIn(r, state)) {
                replyAuthError(res, "Authentication required.", 401);
                return http::Server::HandlerResponse::Handled;
            }
        }
        if (!checkBodyLimit(r, res)) {
            return http::Server::HandlerResponse::Handled;
        }
        return http::Server::HandlerResponse::Unhandled;
    });
    registerAuthRoute(server, state, true);
}

void registerDirectAuth(http::Server& srv, HostState& state) {
    auto& mutex = state.mutex;
    auto& directCfg = state.directCfg;
    auto& authFailures = state.authFailures;
    srv.set_pre_routing_handler([&](const Req& r, Res& res) {
        DirectConfig cfgCopy;
        {
            std::lock_guard lock(mutex);
            cfgCopy = directCfg;
        }
        if (!cfgCopy.enabled || cfgCopy.token.empty()) {
            replyError(res, "Direct Network is disabled.", 403);
            return http::Server::HandlerResponse::Handled;
        }
        auto host = r.get_header_value("Host");
        if (r.has_header("Tailscale-Funnel-Request") || host.empty()) {
            replyError(res, "Direct connection required.", 403);
            return http::Server::HandlerResponse::Handled;
        }
        const bool isHTTPS = true;
        const std::string origin = "https://" + host;
        // Links carry only the generated passcode, never a custom password.
        const bool linkLogin = cfgCopy.passwordHash.empty();
        const std::string peer = directPeerIP(r);

        if (linkLogin && r.method == "GET" && (r.path.starts_with("/T/") || r.path.starts_with("/t/"))) {
            const std::string pathToken = r.path.substr(3);
            if (!pathToken.empty() && pathToken.find('/') == std::string::npos) {
                int retryAfter = 0;
                std::string matchedToken;
                const auto outcome = attemptDirectTokenAuth(state, peer, pathToken, retryAfter, matchedToken);
                if (outcome == DirectAuthResult::RateLimited) {
                    replyAuthError(res, "Too many failed attempts. Try again in a minute.", 429, retryAfter);
                    return http::Server::HandlerResponse::Handled;
                }
                res.status = 302;
                res.set_header("Location", "/");
                res.set_header("Cache-Control", "no-store");
                res.set_header("X-Frame-Options", "DENY");
                res.set_header("X-Content-Type-Options", "nosniff");
                if (outcome == DirectAuthResult::Ok) {
                    res.set_header("Referrer-Policy", "no-referrer");
                    res.set_header("Set-Cookie", makeDirectCookie(matchedToken, isHTTPS));
                }
                res.set_content("", "text/plain");
                return http::Server::HandlerResponse::Handled;
            }
        }

        if (linkLogin && r.method == "GET" && !r.path.starts_with("/api/") && r.has_param("token")) {
            int retryAfter = 0;
            std::string matchedToken;
            const auto outcome = attemptDirectTokenAuth(state, peer, r.get_param_value("token"), retryAfter, matchedToken);
            if (outcome == DirectAuthResult::RateLimited) {
                replyAuthError(res, "Too many failed attempts. Try again in a minute.", 429, retryAfter);
                return http::Server::HandlerResponse::Handled;
            }
            if (outcome == DirectAuthResult::Ok) {
                if (r.path == "/" || r.path == "/index.html" || r.path.starts_with("/display/")) {
                    res.set_header("Cache-Control", "no-store");
                    res.set_header("Set-Cookie", makeDirectCookie(matchedToken, isHTTPS));
                    res.set_header("Referrer-Policy", "no-referrer");
                    return http::Server::HandlerResponse::Unhandled;
                }
                std::string safeLoc = "/";
                if (r.path.size() > 1 && r.path.starts_with("/") && !r.path.starts_with("//") &&
                    r.path.find('\\') == std::string::npos) {
                    safeLoc = r.path;
                }
                res.status = 302;
                res.set_header("Location", safeLoc);
                res.set_header("Cache-Control", "no-store");
                res.set_header("Set-Cookie", makeDirectCookie(matchedToken, isHTTPS));
                res.set_header("X-Frame-Options", "DENY");
                res.set_content("", "text/plain");
                return http::Server::HandlerResponse::Handled;
            }
        }

        if (r.path == "/api/auth" && r.method == "POST") {
            if (!originMatches(r.get_header_value("Origin"), origin)) {
                replyError(res, "Open this action from TailRemote.", 403);
                return http::Server::HandlerResponse::Handled;
            }
            if (!checkBodyLimit(r, res)) {
                return http::Server::HandlerResponse::Handled;
            }
            return http::Server::HandlerResponse::Unhandled;
        }

        if (r.path == "/api/direct" || r.path == "/api/settings" || r.path == "/api/peers") {
            replyError(res, "Local access required.", 403);
            return http::Server::HandlerResponse::Handled;
        }

        bool cookieAuth = false;
        std::string cookieVal;
        if (extractDirectCookie(r, cookieVal)) {
            std::lock_guard lock(mutex);
            cookieAuth = state.authSessions.valid(cookieVal);
            // A stale cookie is normal after a restart and a 256-bit token can't be
            // guessed, so it doesn't count against the rate limit.
            if (!cookieAuth) res.set_header("Set-Cookie", makeClearDirectCookie(isHTTPS));
        }

        if (r.path.starts_with("/api/")) {
            if (!cookieAuth) {
                replyAuthError(res, "Authentication required.", 401);
                return http::Server::HandlerResponse::Handled;
            }
            if (r.method != "GET" && r.method != "HEAD") {
                if (!originMatches(r.get_header_value("Origin"), origin)) {
                    replyError(res, "Open this action from TailRemote.", 403);
                    return http::Server::HandlerResponse::Handled;
                }
                if (!checkBodyLimit(r, res)) {
                    return http::Server::HandlerResponse::Handled;
                }
            }
        }
        return http::Server::HandlerResponse::Unhandled;
    });

    registerAuthRoute(srv, state, false);
}

void expireAuthFailures(HostState& state) {
    const auto now = Clock::now();
    std::lock_guard lock(state.mutex);
    for (auto it = state.authFailures.byPeer.begin(); it != state.authFailures.byPeer.end();) {
        std::erase_if(it->second, [&](const auto& t) { return now - t >= std::chrono::seconds(60); });
        if (it->second.empty()) it = state.authFailures.byPeer.erase(it);
        else ++it;
    }
}
} // namespace tv::host_detail
