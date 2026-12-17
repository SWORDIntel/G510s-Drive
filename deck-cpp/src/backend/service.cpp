#include "service.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <csignal>
#include <cstddef>
#include <cstdint>
#include <ctime>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <limits>
#include <memory>
#include <mutex>
#include <optional>
#include <sstream>
#include <string>
#include <system_error>
#include <thread>
#include <utility>
#include <vector>

#include <cstring>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#include "alerts.h"
#include "audio.h"
#include "events.h"
#include "framebuffer.h"
#include "ipc_server.h"
#include "leds.h"
#include "macros.h"
#include "render.h"
#include "telemetry.h"
#include "transport.h"

namespace g510 {
namespace {

std::atomic<bool> g_shutdown{false};

void signal_handler(int) { g_shutdown.store(true); }

struct ActiveToast {
    std::string message;
    std::chrono::steady_clock::time_point start;
    std::chrono::milliseconds duration{0};
};

struct ToastSlot {
    std::mutex mutex;
    std::optional<ActiveToast> value;
};

const char* const PAGE_NAMES[TOTAL_BUILTIN_PAGES] = {"SYSTEM", "NETWORK", "SECURITY", "MPRIS", "AGENT"};

std::string trim_ws(const std::string& value) {
    static constexpr const char* kWhitespace = " \t\n\r\f\v";
    const auto first = value.find_first_not_of(kWhitespace);
    if (first == std::string::npos) return std::string();
    const auto last = value.find_last_not_of(kWhitespace);
    return value.substr(first, last - first + 1);
}

bool read_file_to_string(const std::string& path, std::string& out) {
    std::ifstream input(path, std::ios::binary);
    if (!input) return false;
    std::ostringstream buffer;
    buffer << input.rdbuf();
    if (input.bad()) return false;
    out = buffer.str();
    return true;
}

bool file_exists(const std::string& path) {
    std::error_code ec;
    return std::filesystem::exists(path, ec) && !ec;
}

bool parse_usize(const std::string& value, std::size_t& out) {
    if (value.empty()) return false;
    std::size_t index = 0;
    if (value[0] == '+') {
        index = 1;
        if (index >= value.size()) return false;
    }
    std::uint64_t result = 0;
    for (; index < value.size(); ++index) {
        const unsigned char c = static_cast<unsigned char>(value[index]);
        if (c < '0' || c > '9') return false;
        const std::uint64_t digit = static_cast<std::uint64_t>(c - '0');
        if (result > (std::numeric_limits<std::uint64_t>::max() - digit) / 10) return false;
        result = result * 10 + digit;
    }
    out = static_cast<std::size_t>(result);
    return true;
}

void set_toast(const std::shared_ptr<ToastSlot>& slot, std::string message,
               std::chrono::milliseconds duration) {
    std::lock_guard<std::mutex> lock(slot->mutex);
    slot->value = ActiveToast{std::move(message), std::chrono::steady_clock::now(), duration};
}

// Rust call sites use `unwrap_or_default()` on telemetry reads; a failed read
// must never take the daemon down.
template <typename T, typename Fn>
T telemetry_or_default(const char* what, Fn&& fn) {
    try {
        return fn();
    } catch (const std::exception& e) {
        std::cerr << "[g510d] Telemetry read failed (" << what << "): " << e.what() << std::endl;
        return T{};
    } catch (...) {
        std::cerr << "[g510d] Telemetry read failed (" << what << "): unknown error" << std::endl;
        return T{};
    }
}

std::pair<std::string, std::string> default_route_or_fallback() {
    try {
        return read_default_route();
    } catch (const std::exception& e) {
        std::cerr << "[g510d] Telemetry read failed (default route): " << e.what() << std::endl;
        return {"vmbr0", "192.168.1.91"};
    } catch (...) {
        std::cerr << "[g510d] Telemetry read failed (default route): unknown error" << std::endl;
        return {"vmbr0", "192.168.1.91"};
    }
}

std::size_t dynamic_page_count(const std::shared_ptr<IpcState>& state) {
    std::lock_guard<std::mutex> lock(state->pages_mutex);
    return state->dynamic_pages.size();
}

std::string page_name_for(const std::shared_ptr<IpcState>& state, std::size_t index) {
    if (index < static_cast<std::size_t>(TOTAL_BUILTIN_PAGES)) {
        return PAGE_NAMES[index];
    }
    const std::size_t dynamic_index = index - static_cast<std::size_t>(TOTAL_BUILTIN_PAGES);
    std::lock_guard<std::mutex> lock(state->pages_mutex);
    if (dynamic_index < state->dynamic_pages.size()) {
        return state->dynamic_pages[dynamic_index].title;
    }
    return "PLUGIN";
}

std::string resolve_restore_color(const std::shared_ptr<IpcState>& state) {
    const LedSnapshot snaps = snapshot();
    const bool m2 = snaps.m2.value_or(false);
    const bool m3 = snaps.m3.value_or(false);
    const bool m1 = snaps.m1.value_or(false);
    std::lock_guard<std::mutex> lock(state->macro_engine_mutex);
    if (state->macro_engine) {
        std::string profile;
        if (m2) {
            profile = "M2";
        } else if (m3) {
            profile = "M3";
        } else if (m1) {
            profile = "M1";
        } else {
            profile = state->macro_engine->active_profile;
        }
        const auto it = state->macro_engine->config.profile_rgb.find(profile);
        if (it != state->macro_engine->config.profile_rgb.end()) {
            return it->second;
        }
        if (profile == "M2") return "#dc0000";
        if (profile == "M3") return "#0000dc";
        return "#00dc00";
    }
    if (m2) return "#dc0000";
    if (m3) return "#0000dc";
    return "#00dc00";
}

void spawn_alert(const RgbAlert& alert, const std::shared_ptr<IpcState>& state) {
    const std::string restore = resolve_restore_color(state);
    const RgbAlert copy = alert;
    try {
        std::thread([copy, restore]() {
            try {
                if (copy.type == RgbAlert::Type::Pulse) {
                    run_pulse_alert(copy.color, copy.duration, restore);
                } else {
                    run_flash_alert(copy.color, copy.times, restore);
                }
            } catch (const std::exception& e) {
                std::cerr << "[g510d] Alert thread error: " << e.what() << std::endl;
            }
        }).detach();
    } catch (const std::exception& e) {
        std::cerr << "[g510d] Failed to spawn alert: " << e.what() << std::endl;
    }
}

void write_key_event(const char* key_name, std::size_t page) {
    const std::string event_path =
        "/run/user/" + std::to_string(::getuid()) + "/g510-key-event.json";
    const std::time_t timestamp = std::time(nullptr);
    std::ostringstream payload;
    payload << "{\"key\":\"" << key_name << "\",\"page\":" << (page + 1)
            << ",\"ts\":" << static_cast<long long>(timestamp) << "}\n";
    std::ofstream output(event_path, std::ios::binary | std::ios::trunc);
    if (output) {
        output << payload.str();
    }
}

void handle_gaming_key(const G510Key& key, const std::shared_ptr<IpcState>& state,
                       const std::shared_ptr<ToastSlot>& toast_slot) {
    if (key.kind == G510Key::Kind::LcdMenu) {
        const int number = key.number;
        if (number == 1 || number == 2) {
            const std::size_t total =
                static_cast<std::size_t>(TOTAL_BUILTIN_PAGES) + dynamic_page_count(state);
            const std::size_t current = state->active_page.load();
            const std::size_t next =
                (number == 1) ? (current + total - 1) % total : (current + 1) % total;
            state->active_page.store(next);
            const std::string name = page_name_for(state, next);
            std::ostringstream message;
            message << (number == 1 ? "◄" : "►") << " PAGE [" << (next + 1) << "/" << total
                    << "]\n  " << name;
            set_toast(toast_slot, message.str(), std::chrono::milliseconds(1200));
            std::cerr << "[g510d] Page -> " << name << std::endl;
            return;
        }
        if (number == 3 || number == 4) {
            const std::size_t current = state->active_page.load();
            const char* name = (number == 3) ? "L3" : "L4";
            write_key_event(name, current);
            std::cerr << "[g510d] " << name << " pressed (Page " << (current + 1) << ")"
                      << std::endl;
            return;
        }
        if (number == 5) {
            const std::size_t total =
                static_cast<std::size_t>(TOTAL_BUILTIN_PAGES) + dynamic_page_count(state);
            state->active_page.store(0);
            std::ostringstream message;
            message << "HOME [1/" << total << "]\n  " << PAGE_NAMES[0];
            set_toast(toast_slot, message.str(), std::chrono::milliseconds(1200));
            std::cerr << "[g510d] Page -> SYSTEM" << std::endl;
            return;
        }
    } else if (key.kind == G510Key::Kind::Profile) {
        const int number = key.number;
        bool activated = false;
        {
            std::lock_guard<std::mutex> lock(state->macro_engine_mutex);
            if (state->macro_engine) {
                state->macro_engine->activate_profile("M" + std::to_string(number));
                activated = true;
            }
        }
        if (activated) {
            const char* description = "CUSTOM";
            if (number == 1) {
                description = "DEV / GENERAL";
            } else if (number == 2) {
                description = "SECURITY LAB";
            } else if (number == 3) {
                description = "MULTIMEDIA";
            }
            std::ostringstream message;
            message << "PROFILE: M" << number << "\n" << description;
            set_toast(toast_slot, message.str(), std::chrono::milliseconds(1500));
        }
        return;
    } else if (key.kind == G510Key::Kind::Mr) {
        std::optional<std::string> message;
        {
            std::lock_guard<std::mutex> lock(state->macro_engine_mutex);
            if (state->macro_engine) {
                message = state->macro_engine->toggle_mr();
            }
        }
        if (message.has_value()) {
            set_toast(toast_slot, *message, std::chrono::milliseconds(1500));
        }
        return;
    } else if (key.kind == G510Key::Kind::Media && key.text == "MICROPHONE_MUTE") {
        const std::optional<bool> muted = toggle_microphone_mute();
        const char* message = "MICROPHONE\n[ TOGGLED ]";
        if (muted.has_value()) {
            message = *muted ? "MICROPHONE\n[ MUTED ]" : "MICROPHONE\n[ ACTIVE ]";
        }
        set_toast(toast_slot, message, std::chrono::milliseconds(1500));
        if (muted.has_value() && *muted) {
            const std::string restore = resolve_restore_color(state);
            std::thread([restore]() { run_flash_alert("#ff8800", 2, restore); }).detach();
        }
        return;
    } else if (key.kind == G510Key::Kind::Media && key.text == "HEADPHONE_MUTE") {
        const std::optional<bool> muted = toggle_audio_mute();
        const char* message = "AUDIO OUTPUT\n[ TOGGLED ]";
        if (muted.has_value()) {
            message = *muted ? "AUDIO OUTPUT\n[ MUTED ]" : "AUDIO OUTPUT\n[ ACTIVE ]";
        }
        set_toast(toast_slot, message, std::chrono::milliseconds(1500));
        return;
    }
    std::lock_guard<std::mutex> lock(state->macro_engine_mutex);
    if (state->macro_engine) {
        state->macro_engine->handle_key(key.name());
    }
}

void key_loop(std::shared_ptr<IpcState> state, std::shared_ptr<ToastSlot> toast_slot) {
    while (!g_shutdown.load()) {
        try {
            std::optional<InputDevice> device_opt;
            for (int attempt = 0; attempt < 60; ++attempt) {
                if (g_shutdown.load()) return;
                auto found = find_gaming_device();
                if (found.has_value()) {
                    device_opt = std::move(found);
                    break;
                }
                std::this_thread::sleep_for(std::chrono::milliseconds(500));
            }

            if (device_opt.has_value()) {
                InputDevice& device = *device_opt;
                std::cout << "[g510d] Monitoring gaming keys on " << device.path << std::endl;
                while (!g_shutdown.load()) {
                    try {
                        const std::vector<KeyEvent> events = read_input_events(device.fd);
                        for (const KeyEvent& event : events) {
                            if (event.type == 1 && event.value == 1) {
                                const auto key = key_from_code(event.code);
                                if (key.has_value()) {
                                    handle_gaming_key(*key, state, toast_slot);
                                }
                            }
                        }
                    } catch (const std::exception& e) {
                        std::cerr << "[g510d] Gaming keys device error: " << e.what()
                                  << ". Reconnecting..." << std::endl;
                        break;
                    }
                    std::this_thread::sleep_for(std::chrono::milliseconds(40));
                }
            } else {
                std::cerr << "[g510d] Gaming evdev node not accessible; retrying in 2s..."
                          << std::endl;
                std::this_thread::sleep_for(std::chrono::seconds(2));
            }
        } catch (const std::exception& e) {
            std::cerr << "[g510d] Gaming keys loop error: " << e.what() << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
        } catch (...) {
            std::cerr << "[g510d] Gaming keys loop error: unknown error" << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
        }
    }
}

void consumer_loop(std::shared_ptr<IpcState> state) {
    while (!g_shutdown.load()) {
        try {
            std::optional<InputDevice> device_opt;
            for (int attempt = 0; attempt < 60; ++attempt) {
                if (g_shutdown.load()) return;
                auto found = find_consumer_device();
                if (found.has_value()) {
                    device_opt = std::move(found);
                    break;
                }
                std::this_thread::sleep_for(std::chrono::milliseconds(500));
            }

            if (device_opt.has_value()) {
                InputDevice& device = *device_opt;
                try {
                    grab_device(device.fd);
                } catch (const std::exception& e) {
                    std::cerr << "[g510d] Consumer control grab failed on " << device.path << ": "
                              << e.what() << std::endl;
                    std::this_thread::sleep_for(std::chrono::seconds(2));
                    continue;
                }
                std::cout << "[g510d] Exclusive grab on volume-capable Consumer Control "
                             "(KEY_VOLUMEDOWN=114, KEY_VOLUMEUP=115) on "
                          << device.path << std::endl;

                auto last_volume_time =
                    std::chrono::steady_clock::now() - std::chrono::seconds(10);

                while (!g_shutdown.load()) {
                    try {
                        const std::vector<KeyEvent> events = read_input_events(device.fd);
                        for (const KeyEvent& event : events) {
                            if (event.type != 1) continue;
                            const std::uint16_t code = event.code;
                            const int value = event.value;
                            std::lock_guard<std::mutex> lock(state->macro_engine_mutex);
                            if (!state->macro_engine) continue;
                            MacroEngine& engine = *state->macro_engine;
                            if (code == 114 || code == 115) {
                                if (engine.config.disable_volume_roller) continue;
                                if (value == 1) {
                                    const auto now = std::chrono::steady_clock::now();
                                    const auto elapsed = now - last_volume_time;
                                    const auto min_interval = std::chrono::milliseconds(
                                        static_cast<long long>(std::max<std::uint64_t>(
                                            engine.config.volume_debounce_ms, 40)));
                                    if (elapsed < min_interval) continue;
                                    last_volume_time = now;
                                    engine.injector.emit_key(code, 1);
                                    engine.injector.emit_key(code, 0);
                                }
                            } else if (code == 113 || (code >= 163 && code <= 166)) {
                                engine.injector.emit_key(code, value);
                            }
                        }
                    } catch (const std::exception& e) {
                        std::cerr << "[g510d] Consumer control device error: " << e.what()
                                  << ". Reconnecting..." << std::endl;
                        break;
                    }
                    std::this_thread::sleep_for(std::chrono::milliseconds(20));
                }
            } else {
                std::this_thread::sleep_for(std::chrono::seconds(2));
            }
        } catch (const std::exception& e) {
            std::cerr << "[g510d] Consumer control loop error: " << e.what() << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
        } catch (...) {
            std::cerr << "[g510d] Consumer control loop error: unknown error" << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
        }
    }
}

void notify_watchdog() {
    const char* notify_socket = std::getenv("NOTIFY_SOCKET");
    if (notify_socket == nullptr || *notify_socket == '\0') return;
    const std::string path(notify_socket);
    const int fd = ::socket(AF_UNIX, SOCK_DGRAM, 0);
    if (fd < 0) return;
    sockaddr_un address{};
    address.sun_family = AF_UNIX;
    if (path.size() >= sizeof(address.sun_path)) {
        ::close(fd);
        return;
    }
    std::memcpy(address.sun_path, path.c_str(), path.size() + 1);
    const socklen_t length = static_cast<socklen_t>(
        offsetof(sockaddr_un, sun_path) + path.size() + 1);
    static constexpr char kMessage[] = "WATCHDOG=1\nREADY=1";
    (void)::sendto(fd, kMessage, sizeof(kMessage) - 1, MSG_NOSIGNAL,
                   reinterpret_cast<sockaddr*>(&address), length);
    ::close(fd);
}

}  // namespace

int run_service(const ServiceOptions& options) {
    g_shutdown.store(false);
    std::signal(SIGINT, signal_handler);
    std::signal(SIGTERM, signal_handler);

    std::cout << "[g510d] Starting G510 background daemon (refresh: " << options.interval
              << "s)..." << std::endl;

    const std::string config_path =
        options.config_path.has_value() ? *options.config_path : default_config_path();
    MacroConfig config = MacroConfig::defaults();
    if (file_exists(config_path)) {
        try {
            config = load_config(config_path);
        } catch (const std::exception& e) {
            std::cerr << "[g510d] Warning: failed to parse " << config_path << ": " << e.what()
                      << std::endl;
            config = MacroConfig::defaults();
        }
    }

    const std::shared_ptr<MacroEngine> engine =
        std::make_shared<MacroEngine>(MacroEngine::with_config(config, config_path));
    auto state = std::make_shared<IpcState>();
    state->macro_engine = engine;
    state->active_page.store(0);
    auto toast_slot = std::make_shared<ToastSlot>();

    std::atomic<bool> ipc_running{true};
    IpcServer server(state);
    try {
        server.start(&ipc_running);
        std::cout << "[g510d] IPC socket server active at " << server.path() << std::endl;
    } catch (const std::exception& e) {
        std::cerr << "[g510d] Warning: failed to start IPC socket: " << e.what() << std::endl;
    }

    std::thread key_thread(key_loop, state, toast_slot);
    std::thread consumer_thread(consumer_loop, state);

    auto cleanup = [&]() {
        ipc_running.store(false);
        server.stop();
        if (key_thread.joinable()) key_thread.join();
        if (consumer_thread.joinable()) consumer_thread.join();
    };

    Transport transport;
    int attempts = 0;
    while (true) {
        try {
            transport = Transport::open();
            std::cout << "[g510d] LCD transport active on " << transport.path() << std::endl;
            break;
        } catch (const std::exception& e) {
            ++attempts;
            if (attempts >= 30 || g_shutdown.load()) {
                std::cerr << "[g510d] Error: cannot open LCD transport after " << attempts
                          << " attempts: " << e.what() << std::endl;
                g_shutdown.store(true);
                cleanup();
                return 1;
            }
            std::cerr << "[g510d] Waiting for LCD transport (" << attempts << "/30): " << e.what()
                      << "..." << std::endl;
            std::this_thread::sleep_for(std::chrono::seconds(1));
        }
    }

    Framebuffer framebuffer;
    CpuCounters prev_cpu = telemetry_or_default<CpuCounters>("cpu counters", CpuCounters::read);
    const std::pair<std::string, std::string> route = default_route_or_fallback();
    const std::string default_iface = route.first;
    const std::string local_ip = route.second;
    std::pair<std::uint64_t, std::uint64_t> prev_net_bytes =
        telemetry_or_default<std::pair<std::uint64_t, std::uint64_t>>(
            "iface bytes", [&default_iface]() { return read_iface_bytes(default_iface); });
    std::chrono::steady_clock::time_point last_net_tick = std::chrono::steady_clock::now();
    const auto step = std::chrono::duration_cast<std::chrono::steady_clock::duration>(
        std::chrono::duration<double>(std::max(options.interval, 0.1)));

    const std::string page_file = "/tmp/g510-page";
    const std::string toast_file = "/tmp/g510-toast";
    const std::string alert_file = "/tmp/g510-alert";

    while (!g_shutdown.load()) {
        // 1. Process pending IPC requests from the socket.
        std::optional<PendingToast> pending_toast;
        {
            std::lock_guard<std::mutex> lock(state->pending_toast_mutex);
            if (state->pending_toast.has_value()) {
                pending_toast = state->pending_toast;
                state->pending_toast.reset();
            }
        }
        if (pending_toast.has_value()) {
            std::string message = std::move(pending_toast->message);
            const auto duration = pending_toast->duration;
            std::lock_guard<std::mutex> lock(toast_slot->mutex);
            toast_slot->value =
                ActiveToast{std::move(message), std::chrono::steady_clock::now(), duration};
        }

        std::optional<std::size_t> pending_page;
        {
            std::lock_guard<std::mutex> lock(state->pending_page_mutex);
            if (state->pending_page.has_value()) {
                pending_page = state->pending_page;
                state->pending_page.reset();
            }
        }
        if (pending_page.has_value()) {
            const std::size_t total =
                static_cast<std::size_t>(TOTAL_BUILTIN_PAGES) + dynamic_page_count(state);
            if (*pending_page >= 1 && *pending_page <= total) {
                state->active_page.store(*pending_page - 1);
            }
        }

        std::optional<RgbAlert> pending_alert;
        {
            std::lock_guard<std::mutex> lock(state->pending_alert_mutex);
            if (state->pending_alert.has_value()) {
                pending_alert = state->pending_alert;
                state->pending_alert.reset();
            }
        }
        if (pending_alert.has_value()) {
            spawn_alert(*pending_alert, state);
        }

        // 2. Check file-based IPC fallbacks.
        if (file_exists(page_file)) {
            std::string content;
            if (read_file_to_string(page_file, content)) {
                std::error_code ec;
                std::filesystem::remove(page_file, ec);
                std::size_t page_number = 0;
                if (parse_usize(trim_ws(content), page_number)) {
                    const std::size_t total =
                        static_cast<std::size_t>(TOTAL_BUILTIN_PAGES) + dynamic_page_count(state);
                    if (page_number >= 1 && page_number <= total) {
                        state->active_page.store(page_number - 1);
                    }
                }
            }
        }

        if (file_exists(toast_file)) {
            std::string content;
            if (read_file_to_string(toast_file, content)) {
                std::error_code ec;
                std::filesystem::remove(toast_file, ec);
                std::string message = trim_ws(content);
                std::lock_guard<std::mutex> lock(toast_slot->mutex);
                toast_slot->value = ActiveToast{std::move(message),
                                                std::chrono::steady_clock::now(),
                                                std::chrono::milliseconds(3000)};
            }
        }

        if (file_exists(alert_file)) {
            std::string content;
            if (read_file_to_string(alert_file, content)) {
                std::error_code ec;
                std::filesystem::remove(alert_file, ec);
                try {
                    const nlohmann::json value = nlohmann::json::parse(content);
                    const RgbAlert alert = parse_alert_json(value);
                    spawn_alert(alert, state);
                } catch (const std::exception&) {
                    // Ignore malformed alert files, matching the Rust serde parse failure.
                }
            }
        }

        try {
            const std::string clock = telemetry_or_default<std::string>("clock", current_time_str);

            // 3. Check active toast overlay.
            bool show_toast = false;
            {
                std::lock_guard<std::mutex> lock(toast_slot->mutex);
                if (toast_slot->value.has_value()) {
                    const ActiveToast& toast = *toast_slot->value;
                    const auto elapsed = std::chrono::steady_clock::now() - toast.start;
                    if (elapsed < toast.duration) {
                        render_toast_screen(framebuffer, toast.message);
                        show_toast = true;
                    } else {
                        toast_slot->value.reset();
                    }
                }
            }

            // 4. Render the active carousel page.
            if (!show_toast) {
                std::vector<DynamicPage> dynamic_pages;
                {
                    std::lock_guard<std::mutex> lock(state->pages_mutex);
                    dynamic_pages = state->dynamic_pages;
                }
                const std::size_t total_pages =
                    static_cast<std::size_t>(TOTAL_BUILTIN_PAGES) + dynamic_pages.size();
                std::size_t page = state->active_page.load();
                if (page >= total_pages) {
                    page = 0;
                    state->active_page.store(0);
                }

                switch (page) {
                    case 0: {
                        const CpuCounters current_cpu = telemetry_or_default<CpuCounters>(
                            "cpu counters", CpuCounters::read);
                        const float cpu_pct = current_cpu.percentage_since(prev_cpu);
                        prev_cpu = current_cpu;
                        const MemoryInfo memory =
                            telemetry_or_default<MemoryInfo>("memory", memory_info);
                        const std::optional<std::uint32_t> temp_c =
                            telemetry_or_default<std::optional<std::uint32_t>>("cpu temp",
                                                                               cpu_temp_celsius);
                        render_system_screen(framebuffer, 0, static_cast<int>(total_pages),
                                             cpu_pct, memory.percentage, temp_c, memory.total_gb,
                                             clock);
                        break;
                    }
                    case 1: {
                        const auto now = std::chrono::steady_clock::now();
                        double elapsed_secs =
                            std::chrono::duration<double>(now - last_net_tick).count();
                        if (elapsed_secs < 0.1) elapsed_secs = 0.1;
                        last_net_tick = now;
                        const auto current_bytes =
                            telemetry_or_default<std::pair<std::uint64_t, std::uint64_t>>(
                                "iface bytes",
                                [&default_iface]() { return read_iface_bytes(default_iface); });
                        const std::uint64_t rx_delta =
                            current_bytes.first > prev_net_bytes.first
                                ? current_bytes.first - prev_net_bytes.first
                                : 0;
                        const std::uint64_t tx_delta =
                            current_bytes.second > prev_net_bytes.second
                                ? current_bytes.second - prev_net_bytes.second
                                : 0;
                        const float rx_kbs = (static_cast<float>(rx_delta) / 1024.0f) /
                                             static_cast<float>(elapsed_secs);
                        const float tx_kbs = (static_cast<float>(tx_delta) / 1024.0f) /
                                             static_cast<float>(elapsed_secs);
                        prev_net_bytes = current_bytes;
                        const bool vpn_active =
                            telemetry_or_default<bool>("vpn", check_vpn);
                        render_network_screen(framebuffer, 1, static_cast<int>(total_pages),
                                              default_iface, local_ip, rx_kbs, tx_kbs, vpn_active,
                                              clock);
                        break;
                    }
                    case 2: {
                        const SecurityStats security =
                            telemetry_or_default<SecurityStats>("security stats",
                                                                read_security_stats);
                        render_security_screen(framebuffer, 2, static_cast<int>(total_pages),
                                               security.failed_ssh_hour, security.vms,
                                               security.containers, clock);
                        break;
                    }
                    case 3: {
                        const MediaInfo media =
                            telemetry_or_default<MediaInfo>("mpris", read_mpris_media);
                        render_media_screen(framebuffer, 3, static_cast<int>(total_pages),
                                            media.status, media.artist, media.title, clock);
                        break;
                    }
                    case 4: {
                        const AgentStatus agent =
                            telemetry_or_default<AgentStatus>("agent status", read_agent_status);
                        render_agent_screen(framebuffer, 4, static_cast<int>(total_pages),
                                            agent.state, agent.task, agent.role, clock);
                        break;
                    }
                    default: {
                        const std::size_t dynamic_index =
                            page - static_cast<std::size_t>(TOTAL_BUILTIN_PAGES);
                        if (dynamic_index < dynamic_pages.size()) {
                            const DynamicPage& page_data = dynamic_pages[dynamic_index];
                            render_dynamic_screen(framebuffer, static_cast<int>(page),
                                                  static_cast<int>(total_pages), page_data.title,
                                                  page_data.line1, page_data.line2, page_data.line3,
                                                  page_data.bar, clock);
                        } else {
                            state->active_page.store(0);
                        }
                        break;
                    }
                }
            }
        } catch (const std::exception& e) {
            std::cerr << "[g510d] Frame render error: " << e.what() << std::endl;
        } catch (...) {
            std::cerr << "[g510d] Frame render error: unknown error" << std::endl;
        }

        try {
            transport.write_framebuffer(framebuffer, options.invert);
            {
                const auto packed = framebuffer.pack_report(options.invert);
                std::lock_guard<std::mutex> lock(state->last_frame_mutex);
                state->last_frame =
                    std::vector<std::uint8_t>(packed.begin(), packed.end());
            }
            notify_watchdog();
        } catch (const std::exception& e) {
            std::cerr << "[g510d] LCD write error: " << e.what()
                      << ". Attempting auto-reconnect..." << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
            try {
                Transport reconnected = Transport::open();
                std::cout << "[g510d] LCD transport auto-reconnected on " << reconnected.path()
                          << std::endl;
                transport = std::move(reconnected);
            } catch (const std::exception&) {
                // Keep the existing transport handle and retry on the next loop.
            }
        }

        std::this_thread::sleep_for(step);
    }

    std::cout << "[g510d] Shutting down cleanly..." << std::endl;
    cleanup();
    return 0;
}

}  // namespace g510
