#include <windows.h>
#include <bcrypt.h>
#include "HostCredentials.h"
#include <cstdint>
#include <vector>

namespace tv {
namespace {

constexpr ULONGLONG kIterations = 210000;
constexpr size_t kSaltLen = 16, kHashLen = 32, kMaxSessions = 64;
constexpr auto kSessionLifetime = std::chrono::hours(24 * 30);

std::string toHex(const uint8_t* data, size_t len) {
    static const char* digits = "0123456789abcdef";
    std::string out;
    out.reserve(len * 2);
    for (size_t i = 0; i < len; ++i) {
        out += digits[data[i] >> 4];
        out += digits[data[i] & 15];
    }
    return out;
}

std::vector<uint8_t> fromHex(std::string_view hex) {
    auto nibble = [](char c) { return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1; };
    std::vector<uint8_t> out;
    if (hex.size() % 2) return out;
    for (size_t i = 0; i < hex.size(); i += 2) {
        int hi = nibble(hex[i]), lo = nibble(hex[i + 1]);
        if (hi < 0 || lo < 0) return {};
        out.push_back(static_cast<uint8_t>(hi << 4 | lo));
    }
    return out;
}

std::string derive(std::string_view password, const std::vector<uint8_t>& salt) {
    BCRYPT_ALG_HANDLE alg = nullptr;
    if (BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, BCRYPT_ALG_HANDLE_HMAC_FLAG) != 0)
        return {};
    uint8_t out[kHashLen]{};
    const auto status = BCryptDeriveKeyPBKDF2(
        alg, reinterpret_cast<PUCHAR>(const_cast<char*>(password.data())), static_cast<ULONG>(password.size()),
        const_cast<PUCHAR>(salt.data()), static_cast<ULONG>(salt.size()), kIterations, out, sizeof(out), 0);
    BCryptCloseAlgorithmProvider(alg, 0);
    return status == 0 ? toHex(out, sizeof(out)) : std::string{};
}

bool randomBytes(uint8_t* out, size_t len) {
    return BCryptGenRandom(nullptr, out, static_cast<ULONG>(len), BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0;
}

} // namespace

bool setHostPassword(DirectConfig& cfg, std::string_view password, std::string* err) {
    if (password.empty()) {
        cfg.agentTokenHash.clear();
        cfg.passwordHash.clear();
        cfg.passwordSalt.clear();
        cfg.allowTerminal = false;
        return true;
    }
    if (password.size() < kMinPasswordLength || password.size() > kMaxPasswordLength) {
        if (err) *err = "Password must be 8 to 128 bytes.";
        return false;
    }
    std::vector<uint8_t> salt(kSaltLen);
    std::string hash;
    if (randomBytes(salt.data(), salt.size())) hash = derive(password, salt);
    if (hash.empty()) {
        if (err) *err = "Could not protect the password.";
        return false;
    }
    cfg.passwordSalt = toHex(salt.data(), salt.size());
    cfg.passwordHash = std::move(hash);
    cfg.agentTokenHash.clear();
    return true;
}

std::string createAgentToken(DirectConfig& cfg) {
    uint8_t raw[24]{};
    if (cfg.passwordHash.empty() || !randomBytes(raw, sizeof(raw))) return {};
    auto token = toHex(raw, sizeof(raw));
    cfg.agentTokenHash = derive(token, fromHex(cfg.passwordSalt));
    return cfg.agentTokenHash.empty() ? std::string{} : token;
}

bool credentialMatches(const DirectConfig& cfg, std::string_view candidate) {
    if (cfg.passwordHash.empty()) return directTokenMatches(candidate, cfg.token);
    if (candidate.empty() || candidate.size() > kMaxPasswordLength) return false;
    const auto hash = derive(candidate, fromHex(cfg.passwordSalt));
    return constantTimeEqual(hash, cfg.passwordHash) ||
           (!cfg.agentTokenHash.empty() && constantTimeEqual(hash, cfg.agentTokenHash));
}

std::shared_ptr<tr_tls_identity_t> tlsIdentity(DirectConfig& cfg, bool& changed) {
    changed = false;
    auto load = [&] {
        const auto key = fromHex(cfg.tlsKey);
        const auto cert = fromHex(cfg.tlsCert);
        tr_tls_identity_t* id = nullptr;
        if (key.size() == TR_TLS_KEY_LEN && !cert.empty())
            id = tr_tls_identity_new(key.data(), cert.data(), cert.size());
        return std::shared_ptr<tr_tls_identity_t>(id, tr_tls_identity_free);
    };
    if (auto id = load()) return id;
    uint8_t key[TR_TLS_KEY_LEN], cert[TR_TLS_CERT_MAX];
    size_t certLen = 0;
    if (tr_tls_generate(key, cert, &certLen) != 0) return nullptr;
    cfg.tlsKey = toHex(key, sizeof(key));
    cfg.tlsCert = toHex(cert, certLen);
    changed = true;
    return load();
}

std::string tlsFingerprint(const DirectConfig& cfg) {
    const auto cert = fromHex(cfg.tlsCert);
    uint8_t digest[32]{};
    if (cert.empty() || BCryptHash(BCRYPT_SHA256_ALG_HANDLE, nullptr, 0, const_cast<PUCHAR>(cert.data()),
                                   static_cast<ULONG>(cert.size()), digest, sizeof(digest)) != 0)
        return {};
    return toHex(digest, sizeof(digest));
}

std::string AuthSessions::issue() {
    uint8_t bytes[32];
    if (!randomBytes(bytes, sizeof(bytes))) return {};
    const auto now = std::chrono::steady_clock::now();
    for (auto it = expires_.begin(); it != expires_.end();) {
        if (now >= it->second) it = expires_.erase(it);
        else ++it;
    }
    // Full table: drop the session closest to expiry.
    if (expires_.size() >= kMaxSessions) {
        auto oldest = expires_.begin();
        for (auto it = expires_.begin(); it != expires_.end(); ++it)
            if (it->second < oldest->second) oldest = it;
        expires_.erase(oldest);
    }
    std::string token = toHex(bytes, sizeof(bytes));
    expires_[token] = now + kSessionLifetime;
    return token;
}

bool AuthSessions::valid(const std::string& token) {
    auto it = expires_.find(token);
    return it != expires_.end() && std::chrono::steady_clock::now() < it->second;
}

} // namespace tv
