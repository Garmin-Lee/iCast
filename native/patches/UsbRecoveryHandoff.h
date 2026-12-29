// iCast additions, GPL-3.0-only.
#pragma once
#include <WinSock2.h>
#include <Windows.h>
#include <objbase.h>
#include "Transport/QtUsbTransport.h"
#include <filesystem>
#include <algorithm>
#include <format>
#include <stdexcept>
#include <string>
#include <string_view>

namespace iPhoneMirror::recovery {
inline constexpr wchar_t ActiveEvent[] = L"Local\\iCast.UsbRecovery.Active.v1";

class Handle final {
public:
    explicit Handle(HANDLE value = nullptr) : value_(value) {}
    ~Handle() { if (value_) CloseHandle(value_); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    HANDLE get() const { return value_; }
private:
    HANDLE value_;
};

inline bool pending() noexcept {
    Handle active(OpenEventW(SYNCHRONIZE, FALSE, ActiveEvent));
    return active.get() != nullptr;
}

inline std::wstring quote(std::wstring_view value) {
    std::wstring result(1, L'"'); std::size_t slashes{};
    for (const auto ch : value) {
        if (ch == L'\\') { ++slashes; continue; }
        result.append(ch == L'"' ? slashes * 2 + 1 : slashes, L'\\');
        result.push_back(ch); slashes = 0;
    }
    result.append(slashes * 2, L'\\'); result.push_back(L'"'); return result;
}

inline std::wstring ascii(std::string_view value) {
    std::wstring result;
    for (std::size_t index{}; index < value.size(); ++index) {
        const auto ch = static_cast<unsigned char>(value[index]);
        // Some libusb0 string descriptors include trailing zero padding.
        // Match the upstream helper's strict widening rules: strip only
        // an all-zero suffix, never truncate a nonempty embedded suffix.
        if (ch == 0) {
            if (!std::all_of(value.begin() + index, value.end(), [](char tail) { return tail == 0; }))
                throw std::runtime_error("Recovery identity has an embedded null");
            break;
        }
        if (ch > 127) throw std::runtime_error("Recovery identity must be ASCII");
        result.push_back(ch);
    }
    return result;
}

// Ready/Go is a two-phase handoff. A timed-out launcher never commits Go,
// so that worker must exit without touching USB and synchronous fallback is
// safe. Once committed, the worker owns recovery independently of this DLL.
inline bool queue(const transport::AppleUsbIdentity& identity, bool probe = false) {
    wchar_t path[32768]{};
    const auto length = GetModuleFileNameW(nullptr, path, 32768);
    if (!length || length >= 32768) throw std::runtime_error("Cannot locate recovery worker directory");
    const auto worker = std::filesystem::path(path).parent_path() / L"icast-recovery.exe";
    if (!std::filesystem::is_regular_file(worker)) throw std::runtime_error("Recovery worker executable is missing");
    GUID guid{}; if (FAILED(CoCreateGuid(&guid))) throw std::runtime_error("Cannot allocate recovery task ID");
    wchar_t token[40]{}; if (!StringFromGUID2(guid, token, 40)) throw std::runtime_error("Cannot format recovery task ID");
    const auto stem = std::wstring(L"Local\\iCast.UsbRecovery.Handoff.") + token;
    Handle ready(CreateEventW(nullptr, TRUE, FALSE, (stem + L".Ready").c_str()));
    Handle go(CreateEventW(nullptr, TRUE, FALSE, (stem + L".Go").c_str()));
    if (!ready.get() || !go.get()) throw std::runtime_error("Cannot create recovery handshake events");
    auto command = quote(worker.wstring()) + (probe ? L" --probe-handoff " : L" --restore-usb ") +
        quote(ascii(identity.serial)) + L" " + std::to_wstring(identity.expected_quicktime_configuration) +
        L" " + quote(ascii(identity.topology_id)) + L" " + quote(token);
    STARTUPINFOW startup{.cb = sizeof(startup)}; PROCESS_INFORMATION process{};
    if (!CreateProcessW(worker.c_str(), command.data(), nullptr, nullptr, FALSE,
            CREATE_NO_WINDOW, nullptr, worker.parent_path().c_str(), &startup, &process))
        throw std::runtime_error(std::format("Start recovery worker failed: {}", GetLastError()));
    Handle thread(process.hThread); Handle child(process.hProcess);
    HANDLE waits[]{ready.get(), child.get()};
    const auto wait = WaitForMultipleObjects(2, waits, FALSE, 2000);
    if (wait != WAIT_OBJECT_0) {
        DWORD exit{}; GetExitCodeProcess(child.get(), &exit);
        throw std::runtime_error(std::format("Recovery handshake not ready: wait={} exit={}", wait, exit));
    }
    // No kill-on-close job: the committed worker must outlive the UI process.
    return SetEvent(go.get()) != FALSE;
}
} // namespace iPhoneMirror::recovery

namespace iPhoneMirror::capture {
bool restore_usb_configuration_worker(const transport::AppleUsbIdentity& identity) noexcept;
}
