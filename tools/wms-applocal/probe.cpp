#define NOMINMAX
#include <windows.h>
#include <mmeapi.h>

#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Devices.Midi2.h>
#include <winrt/Windows.Devices.Midi2.Transports.BasicLoopback.h>

#include <array>
#include <atomic>
#include <chrono>
#include <filesystem>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <thread>

using namespace winrt::Windows::Devices::Midi2;
using namespace winrt::Windows::Devices::Midi2::Transports::BasicLoopback;
using namespace std::chrono_literals;

enum class Stage { Apartment, Activation, Origin, Service, Start, Transport, Creation, WinMM, RoundTrip, Cleanup };
constexpr std::array names{
    "apartment", "activation", "origin", "service", "start", "transport",
    "creation", "winmm", "round-trip", "cleanup"
};

struct Report {
    Stage active{};
    std::array<const char*, names.size()> results{};

    void begin(Stage stage) {
        active = stage;
        std::cout << "begin=" << names[static_cast<size_t>(stage)] << std::endl;
    }

    void record(const char* result) {
        auto index = static_cast<size_t>(active);
        results[index] = result;
        std::cout << "stage=" << names[index] << " verdict=" << result << std::endl;
    }

    ~Report() {
        for (size_t i = 0; i < results.size(); ++i) {
            if (!results[i]) {
                std::cout << "stage=" << names[i] << " verdict=NotRun" << std::endl;
            }
        }
    }
};

struct ServiceStatus {
    DWORD state{};
    DWORD error{};
};

ServiceStatus query_midisrv() {
    using ServiceHandle = std::unique_ptr<std::remove_pointer_t<SC_HANDLE>, decltype(&CloseServiceHandle)>;
    ServiceHandle scm(OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT), CloseServiceHandle);
    if (!scm) {
        return {0, GetLastError()};
    }
    ServiceHandle service(OpenServiceW(scm.get(), L"midisrv", SERVICE_QUERY_STATUS), CloseServiceHandle);
    if (!service) {
        return {0, GetLastError()};
    }
    SERVICE_STATUS status{};
    if (!QueryServiceStatus(service.get(), &status)) {
        return {0, GetLastError()};
    }
    return {status.dwCurrentState, 0};
}

std::filesystem::path module_path(HMODULE module) {
    std::wstring path(32768, L'\0');
    DWORD count = GetModuleFileNameW(module, path.data(), static_cast<DWORD>(path.size()));
    if (count == 0 || count == path.size()) {
        throw std::runtime_error("GetModuleFileNameW failed");
    }
    path.resize(count);
    return path;
}

struct PortMatch {
    UINT count{};
    UINT id{};
};

template<class Caps, class GetCaps>
PortMatch find_port(const std::wstring& name, UINT count, GetCaps get_caps) {
    PortMatch match{};
    for (UINT id = 0; id < count; ++id) {
        Caps caps{};
        if (get_caps(id, &caps, sizeof(caps)) == MMSYSERR_NOERROR && name == caps.szPname) {
            ++match.count;
            match.id = id;
        }
    }
    return match;
}

auto find_ports(const std::wstring& name) {
    return std::pair{
        find_port<MIDIINCAPSW>(name, midiInGetNumDevs(), midiInGetDevCapsW),
        find_port<MIDIOUTCAPSW>(name, midiOutGetNumDevs(), midiOutGetDevCapsW)
    };
}

// Packed WinMM short messages: Note On, CC, Pitch Bend, Note Off (channel 1).
constexpr std::array<DWORD, 4> messages{0x643c90, 0x2a01b0, 0x4d23e0, 0x003c80};

void CALLBACK receive(HMIDIIN, UINT message, DWORD_PTR instance, DWORD_PTR data, DWORD_PTR) {
    if (message != MIM_DATA) {
        return;
    }
    auto& count = *reinterpret_cast<std::atomic<size_t>*>(instance);
    auto index = count.load();
    while (index < messages.size() && (data & 0xffffff) == messages[index]) {
        if (count.compare_exchange_weak(index, index + 1)) {
            return;
        }
    }
}

void check_mm(const char* call, MMRESULT result) {
    if (result != MMSYSERR_NOERROR) {
        throw std::runtime_error(std::string(call) + " MMRESULT=" + std::to_string(result));
    }
}

void round_trip(UINT input_id, UINT output_id) {
    std::atomic<size_t> received{};
    HMIDIIN input{};
    check_mm("midiInOpen", midiInOpen(&input, input_id, reinterpret_cast<DWORD_PTR>(receive),
        reinterpret_cast<DWORD_PTR>(&received), CALLBACK_FUNCTION));
    std::unique_ptr<std::remove_pointer_t<HMIDIIN>, decltype(&midiInClose)> close_input(input, midiInClose);

    HMIDIOUT output{};
    check_mm("midiOutOpen", midiOutOpen(&output, output_id, 0, 0, CALLBACK_NULL));
    std::unique_ptr<std::remove_pointer_t<HMIDIOUT>, decltype(&midiOutClose)> close_output(output, midiOutClose);

    check_mm("midiInStart", midiInStart(input));
    for (auto message : messages) {
        check_mm("midiOutShortMsg", midiOutShortMsg(output, message));
    }
    const auto deadline = std::chrono::steady_clock::now() + 5s;
    while (received.load() != messages.size() && std::chrono::steady_clock::now() < deadline) {
        std::this_thread::sleep_for(10ms);
    }
    check_mm("midiInStop", midiInStop(input));
    std::cout << "ordered_messages=" << received.load() << " expected=" << messages.size() << std::endl;
    if (received.load() != messages.size()) {
        throw std::runtime_error("WinMM receive timeout");
    }
}

void verify_winmm(Report& report, const std::wstring& name) {
    report.begin(Stage::WinMM);
    const auto deadline = std::chrono::steady_clock::now() + 10s;
    for (;;) {
        auto [in, out] = find_ports(name);
        if (in.count > 1 || out.count > 1) {
            throw std::runtime_error("ambiguous WinMM name");
        }
        if (in.count == 1 && out.count == 1) {
            std::cout << "winmm_input=" << in.id << " winmm_output=" << out.id << std::endl;
            report.record("Pass");
            report.begin(Stage::RoundTrip);
            round_trip(in.id, out.id);
            report.record("Pass");
            return;
        }
        if (std::chrono::steady_clock::now() >= deadline) {
            throw std::runtime_error("WinMM enumeration timeout: input_count=" + std::to_string(in.count)
                + " output_count=" + std::to_string(out.count));
        }
        std::this_thread::sleep_for(100ms);
    }
}

void record_failure(Report& report) {
    report.record("Fail");
    try {
        throw;
    } catch (const winrt::hresult_error& e) {
        std::cout << "hresult=0x" << std::hex << static_cast<uint32_t>(e.code()) << std::dec
                  << " error=" << winrt::to_string(e.message()) << std::endl;
    } catch (const std::exception& e) {
        std::cout << "error=" << e.what() << std::endl;
    }
}

bool probe(Report& report, ServiceStatus before) {
    report.begin(Stage::Activation);
    const auto factory = winrt::get_activation_factory<MidiApi, IMidiApiStatics>();
    report.record("Pass");

    report.begin(Stage::Origin);
    const bool system = factory.as<IMidiApiStatics2>().IsSystemProvided();
    const auto adjacent = module_path(nullptr).parent_path() / L"Windows.Devices.Midi2.dll";
    const bool adjacent_loaded = GetModuleHandleW(adjacent.c_str()) != nullptr;
    std::cout << "is_system_provided=" << std::boolalpha << system
              << " adjacent_loaded=" << adjacent_loaded << std::endl;
    if (system || !adjacent_loaded) {
        throw std::runtime_error("activation did not use the staged app-local client");
    }
    report.record("Pass");

    report.begin(Stage::Service);
    if (before.error == ERROR_SERVICE_DOES_NOT_EXIST) {
        report.record("NotRun");
        return false;
    }
    if (before.error != 0) {
        throw std::runtime_error("SCM query failed");
    }
    report.record("Pass");

    report.begin(Stage::Start);
    const bool available = factory.EnsureServiceAvailable();
    const auto after = query_midisrv();
    std::cout << "ensure_service_available=" << available << " service_after_state=" << after.state
              << " service_after_error=" << after.error << std::endl;
    if (!available || after.error != 0 || after.state != SERVICE_RUNNING) {
        throw std::runtime_error("service could not be reached in Running state");
    }
    report.record("Pass");

    report.begin(Stage::Transport);
    if (!MidiBasicLoopbackManager::IsTransportAvailable()) {
        throw std::runtime_error("BLOOP transport not available");
    }
    report.record("Pass");

    report.begin(Stage::Creation);
    GUID unique{};
    winrt::check_hresult(CoCreateGuid(&unique));
    const auto guid = winrt::to_hstring(winrt::guid(unique));
    const std::wstring name = L"RvfBLOOP-" + std::wstring(guid.c_str() + 1, 18);
    const auto [prior_in, prior_out] = find_ports(name);
    if (prior_in.count || prior_out.count) {
        throw std::runtime_error("WinMM name already exists");
    }
    const auto response = MidiBasicLoopbackManager::CreateTransientLoopback(
        MidiBasicLoopbackCreationConfig(MidiBasicLoopbackEndpointDefinition(name, L"Ruviform transient probe", guid)));
    if (!response || !response.Success()) {
        if (response) {
            std::cout << "creation_error_code=" << static_cast<uint32_t>(response.ErrorCode())
                      << " message=" << winrt::to_string(response.ErrorMessage()) << std::endl;
        }
        throw std::runtime_error("CreateTransientLoopback failed");
    }
    const auto entry = response.CreatedLoopbackEntry();
    const auto association = entry.AssociationId();
    bool verified = false;
    try {
        const auto id = entry.EndpointDeviceId();
        if (id.empty()) {
            throw std::runtime_error("missing created endpoint ID");
        }
        std::cout << "endpoint_name=" << winrt::to_string(name) << " endpoint_id=" << winrt::to_string(id)
                  << " association=" << winrt::to_string(winrt::to_hstring(association)) << std::endl;
        report.record("Pass");
        verify_winmm(report, name);
        verified = true;
    } catch (...) {
        record_failure(report);
    }

    report.begin(Stage::Cleanup);
    const auto removal = MidiBasicLoopbackManager::RemoveTransientLoopback(MidiBasicLoopbackRemovalConfig(association));
    if (!removal || !removal.Success()) {
        if (removal) {
            std::cout << "removal_error_code=" << static_cast<uint32_t>(removal.ErrorCode())
                      << " message=" << winrt::to_string(removal.ErrorMessage()) << std::endl;
        }
        throw std::runtime_error("RemoveTransientLoopback failed");
    }
    report.record("Pass");
    return verified;
}

int main() {
#if defined(_M_ARM64) && !defined(_M_ARM64EC)
    std::cout << "process_arch=arm64" << std::endl;
#elif defined(_M_X64) && !defined(_M_ARM64EC)
    std::cout << "process_arch=x64" << std::endl;
#else
#error Unsupported probe architecture
#endif
    Report report;
    const auto before = query_midisrv();
    std::cout << "service_before_state=" << before.state << " service_before_error=" << before.error
              << " midisrv_absent=" << std::boolalpha << (before.error == ERROR_SERVICE_DOES_NOT_EXIST) << std::endl;
    report.begin(Stage::Apartment);
    try {
        winrt::init_apartment();
    } catch (...) {
        record_failure(report);
        return 1;
    }
    report.record("Pass");
    bool verified = false;
    try {
        verified = probe(report, before);
    } catch (...) {
        record_failure(report);
    }
    winrt::uninit_apartment();
    return verified ? 0 : 1;
}
