// Remote files, one-shot commands and interactive terminals.
//
// The host may be running as LocalSystem (service install). Everything here runs
// as the signed-in Windows user, and is refused if that user can't be resolved -
// never as SYSTEM.
#include <winsock2.h>
#include <windows.h>
#include <userenv.h>
#include <wtsapi32.h>
#include <bcrypt.h>
#include <wincrypt.h>
#include "HostInternal.h"
#include "I18n.h"
#include "SettingsStore.h"
#include "transfer/TransferInternal.h"
#include <algorithm>
#include <cstdio>
#include <map>
#include <memory>

#pragma comment(lib, "userenv.lib")
#pragma comment(lib, "crypt32.lib")

namespace tv::host_detail {
namespace {

using transfer_detail::SessionUserImpersonation;

constexpr size_t kMaxEntries = 20000;
constexpr size_t kMaxExecOutput = 1024 * 1024;
constexpr size_t kMaxScript = 8000;
constexpr size_t kTerminalBuffer = 1024 * 1024;
constexpr size_t kMaxTerminals = 8;
constexpr ULONGLONG kTerminalIdleMs = 60'000;

struct Handle {
    HANDLE h = nullptr;
    Handle() = default;
    explicit Handle(HANDLE v) : h(v) {}
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    ~Handle() { reset(); }
    void reset(HANDLE v = nullptr) {
        if (h && h != INVALID_HANDLE_VALUE) CloseHandle(h);
        h = v;
    }
    HANDLE release() { return std::exchange(h, nullptr); }
    explicit operator bool() const { return h && h != INVALID_HANDLE_VALUE; }
};

std::string randomId() {
    unsigned char bytes[16]{};
    if (BCryptGenRandom(nullptr, bytes, sizeof(bytes), BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) return {};
    std::string out;
    char hex[3];
    for (unsigned char b : bytes) {
        std::snprintf(hex, sizeof(hex), "%02x", b);
        out += hex;
    }
    return out;
}

void audit(const Req& r, const char* action, std::string detail) {
    static std::mutex mutex;
    std::wstring path = settings::defaultLocalKeyPath();
    const auto slash = path.find_last_of(L'\\');
    if (slash == std::wstring::npos) return;
    path = path.substr(0, slash + 1) + L"audit.log";
    for (auto& c : detail)
        if (static_cast<unsigned char>(c) < 32) c = ' ';
    if (detail.size() > 500) detail.resize(500);
    SYSTEMTIME t{};
    GetSystemTime(&t);
    char stamp[32];
    std::snprintf(stamp, sizeof(stamp), "%04u-%02u-%02uT%02u:%02u:%02uZ", t.wYear, t.wMonth, t.wDay, t.wHour,
                  t.wMinute, t.wSecond);
    const std::string peer = r.has_header("X-Forwarded-For") ? peerIP(r) : directPeerIP(r);
    const std::string line = std::string(stamp) + " " + peer + " " + action + " " + detail + "\n";
    std::lock_guard lock(mutex);
    Handle file(CreateFileW(path.c_str(), FILE_APPEND_DATA, FILE_SHARE_READ, nullptr, OPEN_ALWAYS,
                            FILE_ATTRIBUTE_NORMAL, nullptr));
    DWORD written = 0;
    if (file) WriteFile(file.h, line.data(), static_cast<DWORD>(line.size()), &written, nullptr);
}

enum class Permission { Files, Terminal };

bool permitted(HostState& state, const Req& r, Res& res, Permission what) {
    const bool local = state.local(r);
    std::lock_guard lock(state.mutex);
    if (!local && !isSignedIn(r, state)) {
        replyError(res, "Authentication required.", 401);
        return false;
    }
    if (what == Permission::Files ? !state.directCfg.allowFiles : !state.directCfg.allowTerminal) {
        replyError(res, what == Permission::Files ? "File access is turned off on this computer."
                                                  : "Terminal access is turned off on this computer.", 403);
        return false;
    }
    return true;
}

// Only drive-letter paths: no relative, device or network (UNC) paths.
bool localPath(const std::string& utf8, std::wstring& out) {
    out = i18n::toWide(utf8);
    if (out.size() < 3 || out.size() > 32000 || !iswalpha(out[0]) || out[1] != L':') return false;
    std::replace(out.begin(), out.end(), L'/', L'\\');
    return out[2] == L'\\' && out.find(L':', 2) == std::wstring::npos && out.find(L'\0') == std::wstring::npos;
}

uint64_t unixSeconds(const FILETIME& ft) {
    const uint64_t ticks = (uint64_t(ft.dwHighDateTime) << 32) | ft.dwLowDateTime;
    return ticks < 116444736000000000ull ? 0 : (ticks - 116444736000000000ull) / 10'000'000ull;
}

std::wstring userProfile() {
    Handle token(transfer_detail::querySessionUserToken());
    wchar_t buf[MAX_PATH]{};
    DWORD len = MAX_PATH;
    if (token && GetUserProfileDirectoryW(token.h, buf, &len)) return buf;
    len = GetEnvironmentVariableW(L"USERPROFILE", buf, MAX_PATH);
    return len && len < MAX_PATH ? std::wstring(buf) : std::wstring(L"C:\\");
}

void listDirectory(const Req& r, Res& res) {
    const std::string requested = r.get_param_value("path");
    SessionUserImpersonation user(true);
    if (!user.ok) return replyError(res, "No signed-in user on this computer.", 409);
    std::wstring dir;
    if (requested.empty()) dir = userProfile();
    else if (!localPath(requested, dir)) return replyError(res, "Enter a full path such as C:\\Users.", 400);
    if (dir.back() != L'\\') dir += L'\\';

    WIN32_FIND_DATAW data{};
    HANDLE find = FindFirstFileExW((dir + L"*").c_str(), FindExInfoBasic, &data, FindExSearchNameMatch, nullptr,
                                   FIND_FIRST_EX_LARGE_FETCH);
    if (find == INVALID_HANDLE_VALUE) {
        const DWORD error = GetLastError();
        if (error != ERROR_FILE_NOT_FOUND)
            return replyError(res, error == ERROR_ACCESS_DENIED ? "Access denied." : "Folder not found.",
                              error == ERROR_ACCESS_DENIED ? 403 : 404);
    }
    auto doc = MutJsonDoc::object();
    doc.root().set("path", i18n::toUtf8(dir));
    auto drives = doc.root().addArr("drives");
    const DWORD mask = GetLogicalDrives();
    for (int i = 0; i < 26; ++i)
        if (mask & (1u << i)) drives.push(std::string{char('A' + i), ':', '\\'});
    auto entries = doc.root().addArr("entries");
    size_t count = 0;
    if (find != INVALID_HANDLE_VALUE) {
        do {
            const std::wstring_view name = data.cFileName;
            if (name == L"." || name == L"..") continue;
            const bool isDir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
            auto row = entries.pushObj();
            row.set("name", i18n::toUtf8(name))
               .set("dir", isDir)
               .set("hidden", (data.dwFileAttributes & FILE_ATTRIBUTE_HIDDEN) != 0)
               .set("size", isDir ? uint64_t{0} : (uint64_t(data.nFileSizeHigh) << 32) | data.nFileSizeLow)
               .set("modified", unixSeconds(data.ftLastWriteTime));
        } while (++count < kMaxEntries && FindNextFileW(find, &data));
        FindClose(find);
    }
    doc.root().set("truncated", count >= kMaxEntries);
    reply(res, doc);
}

void readFile(const Req& r, Res& res) {
    std::wstring path;
    if (!localPath(r.get_param_value("path"), path)) return replyError(res, "Invalid path.", 400);
    SessionUserImpersonation user(true);
    if (!user.ok) return replyError(res, "No signed-in user on this computer.", 409);
    Handle file(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN, nullptr));
    if (!file || GetFileType(file.h) != FILE_TYPE_DISK)
        return replyError(res, "Could not open the file.", GetLastError() == ERROR_ACCESS_DENIED ? 403 : 404);
    audit(r, "read", i18n::toUtf8(path));
    if (!res.file(file.release(), "application/octet-stream")) replyError(res, "Could not read the file.", 500);
}

// Streams into a temporary file next to the target, then renames over it.
void writeFile(const Req& r, Res& res, const http::ContentReader& reader) {
    std::wstring path;
    if (!localPath(r.get_param_value("path"), path) || path.back() == L'\\')
        return replyError(res, "Invalid path.", 400);
    const bool overwrite = r.get_param_value("overwrite") == "1";
    SessionUserImpersonation user(true);
    if (!user.ok) return replyError(res, "No signed-in user on this computer.", 409);
    if (!overwrite && GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES)
        return replyError(res, "A file with that name already exists.", 409);
    const std::wstring temp = path + L".partial-" + i18n::toWide(randomId().substr(0, 8));
    Handle file(CreateFileW(temp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file)
        return replyError(res, "Could not create the file.", GetLastError() == ERROR_ACCESS_DENIED ? 403 : 404);
    uint64_t total = 0;
    const bool received = reader([&](const char* data, size_t len) {
        http::globalTransferPacer().pace(len, res.stopFlag);
        DWORD written = 0;
        total += len;
        return WriteFile(file.h, data, static_cast<DWORD>(len), &written, nullptr) && written == len;
    });
    file.reset();
    if (!received || total != r.contentLength ||
        !MoveFileExW(temp.c_str(), path.c_str(), overwrite ? MOVEFILE_REPLACE_EXISTING : 0)) {
        DeleteFileW(temp.c_str());
        return replyError(res, "The transfer did not complete.", 500);
    }
    audit(r, "write", i18n::toUtf8(path));
    auto doc = MutJsonDoc::object();
    doc.root().set("size", total);
    reply(res, doc);
}

void makeDirectory(const Req& r, Res& res) {
    auto body = parseBody(r.body);
    std::wstring path;
    if (!body || !localPath(body.root().str("path"), path)) return replyError(res, "Invalid path.", 400);
    SessionUserImpersonation user(true);
    if (!user.ok) return replyError(res, "No signed-in user on this computer.", 409);
    if (!CreateDirectoryW(path.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS)
        return replyError(res, "Could not create the folder.", GetLastError() == ERROR_ACCESS_DENIED ? 403 : 404);
    audit(r, "mkdir", i18n::toUtf8(path));
    replyEmpty(res, 200);
}

// A process tree that dies with its job handle.
struct Child {
    Handle process, job;
    void kill() {
        if (job) TerminateJobObject(job.h, 1);
    }
};

// Starts `command` as the signed-in user, inside `child.job`.
bool startAsUser(std::wstring command, STARTUPINFOEXW& si, BOOL inherit, DWORD flags, Child& child) {
    bool isSystem = false;
    if (!transfer_detail::isLocalSystemProcess(isSystem)) return false;
    child.job.reset(CreateJobObjectW(nullptr, nullptr));
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!child.job ||
        !SetInformationJobObject(child.job.h, JobObjectExtendedLimitInformation, &limits, sizeof(limits)))
        return false;
    const std::wstring cwd = userProfile();
    flags |= CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    PROCESS_INFORMATION pi{};
    BOOL ok = FALSE;
    if (isSystem) {
        Handle token(transfer_detail::querySessionUserToken());
        if (!token) return false;
        void* environment = nullptr;
        if (!CreateEnvironmentBlock(&environment, token.h, FALSE)) return false;
        ok = CreateProcessAsUserW(token.h, nullptr, command.data(), nullptr, nullptr, inherit, flags, environment,
                                  cwd.c_str(), &si.StartupInfo, &pi);
        DestroyEnvironmentBlock(environment);
    } else {
        ok = CreateProcessW(nullptr, command.data(), nullptr, nullptr, inherit, flags, nullptr, cwd.c_str(),
                            &si.StartupInfo, &pi);
    }
    if (!ok) return false;
    Handle thread(pi.hThread);
    child.process.reset(pi.hProcess);
    if (!AssignProcessToJobObject(child.job.h, pi.hProcess)) {
        TerminateProcess(pi.hProcess, 1);
        return false;
    }
    ResumeThread(thread.h);
    return true;
}

std::wstring powershell() {
    wchar_t system[MAX_PATH]{};
    GetSystemDirectoryW(system, MAX_PATH);
    return L"\"" + std::wstring(system) + L"\\WindowsPowerShell\\v1.0\\powershell.exe\"";
}

void drain(HANDLE pipe, std::string& out, bool& truncated) {
    char buf[8192];
    DWORD got = 0;
    while (ReadFile(pipe, buf, sizeof(buf), &got, nullptr) && got) {
        const size_t room = kMaxExecOutput - out.size();
        out.append(buf, std::min<size_t>(room, got));
        truncated |= got > room;
    }
}

// Output is valid UTF-8 or JSON encoding would fail, so replace anything else.
std::string cleanUtf8(const std::string& raw) { return i18n::toUtf8(i18n::toWide(raw)); }

void runCommand(const Req& r, Res& res) {
    auto body = parseBody(r.body);
    if (!body) return replyError(res, "Invalid JSON body", 400);
    const std::string command = body.root().str("command");
    const int timeout = std::clamp(body.root().i32("timeoutSeconds", 60), 1, 600);
    if (command.empty() || command.size() > kMaxScript) return replyError(res, "Command is empty or too long.", 400);
    const std::wstring script =
        L"$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[Text.Encoding]::UTF8\n" +
        i18n::toWide(command) + L"\nif($?){exit 0}elseif($LASTEXITCODE){exit $LASTEXITCODE}else{exit 1}";
    DWORD length = 0;
    const auto* bytes = reinterpret_cast<const BYTE*>(script.data());
    const DWORD size = static_cast<DWORD>(script.size() * sizeof(wchar_t));
    CryptBinaryToStringW(bytes, size, CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF, nullptr, &length);
    std::wstring encoded(length, L'\0');
    if (!CryptBinaryToStringW(bytes, size, CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF, encoded.data(), &length))
        return replyError(res, "Could not encode the command.", 500);
    encoded.resize(length);

    SECURITY_ATTRIBUTES inherit{sizeof(inherit), nullptr, TRUE};
    Handle outRead, outWrite, errRead, errWrite;
    if (!CreatePipe(&outRead.h, &outWrite.h, &inherit, 0) || !CreatePipe(&errRead.h, &errWrite.h, &inherit, 0))
        return replyError(res, "Could not start the command.", 500);
    SetHandleInformation(outRead.h, HANDLE_FLAG_INHERIT, 0);
    SetHandleInformation(errRead.h, HANDLE_FLAG_INHERIT, 0);
    Handle nul(CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ, &inherit, OPEN_EXISTING, 0, nullptr));

    // Hand down exactly these three handles, not whatever else is inheritable.
    HANDLE handles[] = {nul.h, outWrite.h, errWrite.h};
    SIZE_T attributeSize = 0;
    InitializeProcThreadAttributeList(nullptr, 1, 0, &attributeSize);
    std::vector<unsigned char> attributes(attributeSize);
    STARTUPINFOEXW si{};
    si.StartupInfo.cb = sizeof(si);
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = nul.h;
    si.StartupInfo.hStdOutput = outWrite.h;
    si.StartupInfo.hStdError = errWrite.h;
    si.lpAttributeList = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(attributes.data());
    if (!InitializeProcThreadAttributeList(si.lpAttributeList, 1, 0, &attributeSize) ||
        !UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles,
                                   sizeof(handles), nullptr, nullptr))
        return replyError(res, "Could not start the command.", 500);

    audit(r, "exec", command);
    Child child;
    const bool started = startAsUser(powershell() + L" -NoLogo -NoProfile -NonInteractive -OutputFormat Text "
                                     L"-EncodedCommand " + encoded, si, TRUE, CREATE_NO_WINDOW, child);
    DeleteProcThreadAttributeList(si.lpAttributeList);
    outWrite.reset();
    errWrite.reset();
    if (!started) return replyError(res, "Could not start a shell for the signed-in user.", 409);

    std::string out, err;
    bool outTruncated = false, errTruncated = false;
    std::thread outThread(drain, outRead.h, std::ref(out), std::ref(outTruncated));
    std::thread errThread(drain, errRead.h, std::ref(err), std::ref(errTruncated));
    const ULONGLONG deadline = GetTickCount64() + static_cast<ULONGLONG>(timeout) * 1000;
    bool timedOut = false;
    while (WaitForSingleObject(child.process.h, 100) == WAIT_TIMEOUT) {
        if (GetTickCount64() >= deadline || (res.stopFlag && res.stopFlag->load())) {
            timedOut = true;
            break;
        }
    }
    DWORD exitCode = 1;
    if (!timedOut) GetExitCodeProcess(child.process.h, &exitCode);
    // Ends leftovers that would otherwise hold the pipes open.
    child.kill();
    outThread.join();
    errThread.join();

    auto doc = MutJsonDoc::object();
    doc.root().set("exitCode", static_cast<uint64_t>(exitCode))
              .set("timedOut", timedOut)
              .set("truncated", outTruncated || errTruncated)
              .set("stdout", cleanUtf8(out))
              .set("stderr", cleanUtf8(err));
    reply(res, doc);
}

struct Terminal {
    Child child;
    HPCON console = nullptr;
    Handle input, output;
    std::thread reader;
    std::mutex mutex;
    std::condition_variable changed;
    std::string buffer;
    uint64_t start = 0;  // stream offset of buffer[0]
    bool closed = false;
    std::atomic<ULONGLONG> lastPoll{GetTickCount64()};

    ~Terminal() {
        child.kill();
        // Closing the console ends the output pipe, which ends the reader.
        if (console) ClosePseudoConsole(console);
        if (reader.joinable()) reader.join();
    }

    void read() {
        char buf[8192];
        DWORD got = 0;
        while (ReadFile(output.h, buf, sizeof(buf), &got, nullptr) && got) {
            std::lock_guard lock(mutex);
            buffer.append(buf, got);
            if (buffer.size() > kTerminalBuffer) {
                const size_t drop = buffer.size() - kTerminalBuffer;
                buffer.erase(0, drop);
                start += drop;
            }
            changed.notify_all();
        }
        std::lock_guard lock(mutex);
        closed = true;
        changed.notify_all();
    }
};

COORD terminalSize(const JsonVal& body) {
    return {static_cast<SHORT>(std::clamp(body.i32("cols", 80), 2, 500)),
            static_cast<SHORT>(std::clamp(body.i32("rows", 24), 1, 300))};
}

std::shared_ptr<Terminal> openShell(COORD size) {
    auto t = std::make_shared<Terminal>();
    Handle inRead, outWrite;
    if (!CreatePipe(&inRead.h, &t->input.h, nullptr, 0) || !CreatePipe(&t->output.h, &outWrite.h, nullptr, 0) ||
        FAILED(CreatePseudoConsole(size, inRead.h, outWrite.h, 0, &t->console)))
        return nullptr;
    SIZE_T attributeSize = 0;
    InitializeProcThreadAttributeList(nullptr, 1, 0, &attributeSize);
    std::vector<unsigned char> attributes(attributeSize);
    STARTUPINFOEXW si{};
    si.StartupInfo.cb = sizeof(si);
    // Without this the child would inherit redirected handles instead of the console.
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(attributes.data());
    if (!InitializeProcThreadAttributeList(si.lpAttributeList, 1, 0, &attributeSize) ||
        !UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, t->console,
                                   sizeof(t->console), nullptr, nullptr))
        return nullptr;
    t->reader = std::thread([raw = t.get()] { raw->read(); });
    const bool started = startAsUser(powershell() + L" -NoLogo", si, FALSE, 0, t->child);
    DeleteProcThreadAttributeList(si.lpAttributeList);
    return started ? t : nullptr;
}

} // namespace

class TerminalHub {
public:
    explicit TerminalHub(HostState& state) : state_(state), watchdog_([this](std::stop_token stop) { watch(stop); }) {}

    std::string add(std::shared_ptr<Terminal> t) {
        std::lock_guard lock(mutex_);
        if (terminals_.size() >= kMaxTerminals) return {};
        std::string id = randomId();
        if (!id.empty()) terminals_[id] = std::move(t);
        return id;
    }
    std::shared_ptr<Terminal> find(const std::string& id) {
        std::lock_guard lock(mutex_);
        auto it = terminals_.find(id);
        return it == terminals_.end() ? nullptr : it->second;
    }
    void remove(const std::string& id) {
        std::shared_ptr<Terminal> gone;  // destroyed outside the lock
        std::lock_guard lock(mutex_);
        if (auto it = terminals_.find(id); it != terminals_.end()) {
            gone = std::move(it->second);
            terminals_.erase(it);
        }
    }

private:
    // Ends shells nobody is reading, and all of them once access is turned off.
    void watch(std::stop_token stop) {
        while (!stop.stop_requested()) {
            for (int i = 0; i < 10 && !stop.stop_requested(); ++i) Sleep(100);
            bool allowed = false;
            {
                std::lock_guard lock(state_.mutex);
                allowed = state_.directCfg.allowTerminal;
            }
            std::vector<std::shared_ptr<Terminal>> gone;
            std::lock_guard lock(mutex_);
            for (auto it = terminals_.begin(); it != terminals_.end();) {
                if (!allowed || GetTickCount64() - it->second->lastPoll.load() > kTerminalIdleMs) {
                    gone.push_back(std::move(it->second));
                    it = terminals_.erase(it);
                } else {
                    ++it;
                }
            }
        }
    }

    HostState& state_;
    std::mutex mutex_;
    std::map<std::string, std::shared_ptr<Terminal>> terminals_;
    std::jthread watchdog_;
};

void registerRemoteRoutes(http::Server& srv, HostState& state) {
    if (!state.terminals) state.terminals = std::make_shared<TerminalHub>(state);
    TerminalHub* hub = state.terminals.get();
    using Files = Permission;

    srv.Get("/api/fs/list", [&state](const Req& r, Res& res) {
        if (permitted(state, r, res, Files::Files)) listDirectory(r, res);
    });
    srv.Get("/api/fs/read", [&state](const Req& r, Res& res) {
        if (permitted(state, r, res, Files::Files)) readFile(r, res);
    });
    srv.Post("/api/fs/write", [&state](const Req& r, Res& res, const http::ContentReader& reader) {
        if (permitted(state, r, res, Files::Files)) writeFile(r, res, reader);
    });
    srv.Post("/api/fs/mkdir", [&state](const Req& r, Res& res) {
        if (permitted(state, r, res, Files::Files)) makeDirectory(r, res);
    });
    srv.Post("/api/exec", [&state](const Req& r, Res& res) {
        if (permitted(state, r, res, Permission::Terminal)) runCommand(r, res);
    });

    srv.Post("/api/term", [&state, hub](const Req& r, Res& res) {
        if (!permitted(state, r, res, Permission::Terminal)) return;
        auto body = parseBody(r.body);
        if (!body) return replyError(res, "Invalid JSON body", 400);
        auto terminal = openShell(terminalSize(body.root()));
        if (!terminal) return replyError(res, "Could not start a shell for the signed-in user.", 409);
        const std::string id = hub->add(std::move(terminal));
        if (id.empty()) return replyError(res, "Too many open terminals.", 429);
        audit(r, "terminal", id.substr(0, 8));
        auto doc = MutJsonDoc::object();
        doc.root().set("id", id);
        reply(res, doc);
    });
    // Long poll: waits up to 20 s for output past `after`.
    srv.Get("/api/term/{id}/output", [&state, hub](const Req& r, Res& res) {
        if (!permitted(state, r, res, Permission::Terminal)) return;
        auto t = hub->find(r.segment);
        if (!t) return replyError(res, "Terminal closed.", 404);
        uint64_t after = std::strtoull(r.get_param_value("after").c_str(), nullptr, 10);
        std::unique_lock lock(t->mutex);
        for (int i = 0; i < 100 && !t->closed && after >= t->start + t->buffer.size(); ++i) {
            if (res.stopFlag && res.stopFlag->load()) break;
            t->lastPoll = GetTickCount64();
            t->changed.wait_for(lock, std::chrono::milliseconds(200));
        }
        t->lastPoll = GetTickCount64();
        const uint64_t end = t->start + t->buffer.size();
        after = std::clamp(after, t->start, end);
        res.set_content(t->buffer.substr(static_cast<size_t>(after - t->start)), "application/octet-stream");
        res.set_header("X-Next-Offset", std::to_string(end));
        if (t->closed) res.set_header("X-Closed", "1");
    });
    srv.Post("/api/term/{id}/input", [&state, hub](const Req& r, Res& res) {
        if (!permitted(state, r, res, Permission::Terminal)) return;
        auto t = hub->find(r.segment);
        DWORD written = 0;
        if (!t || !WriteFile(t->input.h, r.body.data(), static_cast<DWORD>(r.body.size()), &written, nullptr))
            return replyError(res, "Terminal closed.", 404);
        replyEmpty(res, 200);
    });
    srv.Post("/api/term/{id}/resize", [&state, hub](const Req& r, Res& res) {
        if (!permitted(state, r, res, Permission::Terminal)) return;
        auto t = hub->find(r.segment);
        auto body = parseBody(r.body);
        if (!t || !body) return replyError(res, "Terminal closed.", 404);
        ResizePseudoConsole(t->console, terminalSize(body.root()));
        replyEmpty(res, 200);
    });
    srv.Delete("/api/term/{id}", [&state, hub](const Req& r, Res& res) {
        if (!permitted(state, r, res, Permission::Terminal)) return;
        hub->remove(r.segment);
        replyEmpty(res, 200);
    });
}

} // namespace tv::host_detail
