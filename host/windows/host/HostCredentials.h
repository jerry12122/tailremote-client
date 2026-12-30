#pragma once
#include "DirectNetwork.h"
#include "SmallContainers.h"
#include "tr_tls.h"
#include <chrono>
#include <memory>
#include <string>
#include <string_view>

namespace tv {

constexpr size_t kMinPasswordLength = 8;
constexpr size_t kMaxPasswordLength = 128;

// Stores only a salted PBKDF2 hash. An empty password removes it and turns
// terminal access off.
bool setHostPassword(DirectConfig& cfg, std::string_view password, std::string* err = nullptr);
// A second credential for agents, revocable without changing the password. Needs a
// password first; changing the password revokes it. Returns the token, or "" on failure.
std::string createAgentToken(DirectConfig& cfg);
// The custom password when one is set, otherwise the generated passcode. Slow
// by design with a password: do not call while holding a lock.
bool credentialMatches(const DirectConfig& cfg, std::string_view candidate);

// Loads the persisted HTTPS identity, creating it first if needed. `changed`
// tells the caller to save cfg.
std::shared_ptr<tr_tls_identity_t> tlsIdentity(DirectConfig& cfg, bool& changed);
// Lower-case hex SHA-256 of the certificate, for clients to pin.
std::string tlsFingerprint(const DirectConfig& cfg);

// Signed-in browsers and clients. Memory only, so a restart signs everyone out.
// Not thread safe: guard with HostState::mutex.
class AuthSessions {
public:
    std::string issue();
    bool valid(const std::string& token);
    void clear() { expires_ = {}; }
private:
    tv::FlatMap<std::string, std::chrono::steady_clock::time_point> expires_;
};

} // namespace tv
