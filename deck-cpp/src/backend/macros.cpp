#include "macros.h"

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <initializer_list>
#include <limits>
#include <linux/input.h>
#include <linux/uinput.h>
#include <nlohmann/json.hpp>
#include <signal.h>
#include <spawn.h>
#include <sstream>
#include <stdexcept>
#include <string>
#include <sys/ioctl.h>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>

extern char** environ;

#include "events.h"
#include "leds.h"

namespace g510 {
namespace {

using json = nlohmann::json;

void report_uinput_error(const char* what) {
    std::fprintf(stderr, "[g510ctl] uinput %s failed: %s\n", what, std::strerror(errno));
}

// Reaps a fire-and-forget macro child on a detached thread, avoiding zombies
// without blocking the event loop.
void reap_child_detached(pid_t pid) {
    std::thread([pid]() {
        int status = 0;
        while (::waitpid(pid, &status, 0) < 0 && errno == EINTR) {
        }
    }).detach();
}

// Starts argv[0] with stdio on /dev/null. All argv and spawn state is built
// before the spawn so no allocation or fd cleanup runs in a forked child.
void spawn_detached(const std::vector<std::string>& argv) {
    if (argv.empty()) return;

    std::vector<char*> args;
    args.reserve(argv.size() + 1);
    for (const std::string& arg : argv) args.push_back(const_cast<char*>(arg.c_str()));
    args.push_back(nullptr);

    posix_spawn_file_actions_t actions;
    if (posix_spawn_file_actions_init(&actions) != 0) return;
    int rc = posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDWR, 0);
    if (rc == 0) rc = posix_spawn_file_actions_adddup2(&actions, STDIN_FILENO, STDOUT_FILENO);
    if (rc == 0) rc = posix_spawn_file_actions_adddup2(&actions, STDIN_FILENO, STDERR_FILENO);
    if (rc != 0) {
        posix_spawn_file_actions_destroy(&actions);
        return;
    }

    posix_spawnattr_t attr;
    if (posix_spawnattr_init(&attr) != 0) {
        posix_spawn_file_actions_destroy(&actions);
        return;
    }
    sigset_t empty_mask;
    sigemptyset(&empty_mask);
    sigset_t default_set;
    sigfillset(&default_set);
    posix_spawnattr_setsigmask(&attr, &empty_mask);
    posix_spawnattr_setsigdefault(&attr, &default_set);
    posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF);

    pid_t pid = -1;
    const int spawn_rc = ::posix_spawnp(&pid, args[0], &actions, &attr, args.data(), environ);
    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
    if (spawn_rc != 0 || pid <= 0) return;
    reap_child_detached(pid);
}

bool is_valid_profile(const std::string& name) {
    return name == "M1" || name == "M2" || name == "M3";
}

MacroAction exec_action(std::initializer_list<const char*> cmd) {
    MacroAction action;
    action.type = MacroActionType::Exec;
    for (const char* arg : cmd) action.argv.emplace_back(arg);
    return action;
}

MacroAction keys_action(std::initializer_list<const char*> keys) {
    MacroAction action;
    action.type = MacroActionType::Keys;
    for (const char* key : keys) action.keys.emplace_back(key);
    return action;
}

void add_lenny_actions(std::map<std::string, MacroAction>& profile) {
    profile["G16"] = exec_action({"/usr/local/bin/g510-type", "--text", "( ͡° ͜ʖ ͡°)",
                                  "--pause-ms", "120", "--enter", "--toast",
                                  "G16 MACRO\nLENNY [ENTER]"});
    profile["G17"] = exec_action({"/usr/local/bin/g510-type", "--text", "( ͡° ͜ʖ ͡°)",
                                  "--pause-ms", "60", "--enter", "--repeat", "3",
                                  "--gap-ms", "25", "--toast",
                                  "G17 MACRO\nLENNY TRIPLE TAP"});
    profile["G18"] = exec_action({"/usr/local/bin/g510-type", "--text",
                                  "( ͡°( ͡° ͜ʖ( ͡° ͜ʖ ͡°)ʖ ͡°) ͡°)", "--pause-ms", "120",
                                  "--enter", "--toast", "G18 MACRO\nNESTED LENNY [ENTER]"});
}

std::map<std::string, std::map<std::string, MacroAction>> default_profiles() {
    std::map<std::string, std::map<std::string, MacroAction>> profiles;

    // PROFILE M1: Development & Daily Driving (Green #00dc00)
    std::map<std::string, MacroAction> m1;
    m1["G1"] = exec_action({"/usr/bin/x-terminal-emulator"});
    m1["G2"] = exec_action({"/usr/bin/konsole"});
    m1["G3"] = exec_action({"/usr/local/bin/g510ctl", "page", "1"});
    m1["G4"] = exec_action({"/usr/bin/git", "status"});
    m1["G5"] = exec_action({"/usr/bin/git", "diff", "--stat"});
    m1["G6"] = exec_action({"/usr/bin/git", "pull"});
    m1["G7"] = exec_action({"/home/john/.cargo/bin/cargo", "check"});
    m1["G8"] = exec_action({"/home/john/.cargo/bin/cargo", "test"});
    m1["G9"] = exec_action({"/home/john/.cargo/bin/cargo", "build", "--release"});
    m1["G10"] = keys_action({"KEY_LEFTCTRL", "KEY_L"});
    m1["G11"] = exec_action({"/usr/local/bin/g510ctl", "toast", "DEV PROFILE\nM1 Active"});
    m1["G12"] = exec_action({"/usr/local/bin/g510ctl", "page", "5"});
    m1["G13"] = keys_action({"KEY_LEFTCTRL", "KEY_C"});
    m1["G14"] = keys_action({"KEY_LEFTCTRL", "KEY_V"});
    m1["G15"] = keys_action({"KEY_LEFTCTRL", "KEY_F"});
    add_lenny_actions(m1);
    profiles["M1"] = m1;

    // PROFILE M2: Workbench & Security Lab (Red #dc0000)
    std::map<std::string, MacroAction> m2;
    m2["G1"] = exec_action({"/usr/local/bin/g510ctl", "page", "3"});
    m2["G2"] = exec_action({"/usr/local/bin/g510ctl", "page", "2"});
    m2["G3"] = exec_action({"/usr/local/bin/g510ctl", "toast", "SECURITY LAB\nRunning Diagnostics"});
    m2["G4"] = exec_action({"/usr/bin/docker", "ps"});
    m2["G5"] = exec_action({"/usr/bin/journalctl", "-u", "ssh", "-n", "10"});
    m2["G6"] = exec_action({"/usr/local/bin/g510ctl", "toast", "NETWORK AUDIT\nInterfaces Verified"});
    m2["G7"] = exec_action({"/usr/local/bin/g510ctl", "page", "1"});
    m2["G8"] = exec_action({"/usr/local/bin/g510ctl", "toast", "SANDBOX CHECK\nVMs Verified"});
    m2["G9"] = exec_action({"/usr/local/bin/g510ctl", "toast", "SNAPSHOT\nState Saved"});
    m2["G10"] = keys_action({"KEY_LEFTCTRL", "KEY_C"});
    m2["G11"] = keys_action({"KEY_LEFTCTRL", "KEY_V"});
    m2["G12"] = keys_action({"KEY_LEFTCTRL", "KEY_L"});
    m2["G13"] = exec_action({"/usr/local/bin/g510ctl", "toast", "LAB M2\nG13 Trigger"});
    m2["G14"] = exec_action({"/usr/local/bin/g510ctl", "toast", "LAB M2\nG14 Trigger"});
    m2["G15"] = exec_action({"/usr/local/bin/g510ctl", "toast", "LAB M2\nG15 Trigger"});
    add_lenny_actions(m2);
    profiles["M2"] = m2;

    // PROFILE M3: Communications & Multimedia (Blue #0000dc)
    std::map<std::string, MacroAction> m3;
    m3["G1"] = exec_action({"/usr/bin/playerctl", "play-pause"});
    m3["G2"] = exec_action({"/usr/bin/playerctl", "next"});
    m3["G3"] = exec_action({"/usr/bin/playerctl", "previous"});
    m3["G4"] = exec_action({"/usr/bin/playerctl", "volume", "0.05+"});
    m3["G5"] = exec_action({"/usr/bin/playerctl", "volume", "0.05-"});
    m3["G6"] = exec_action({"/usr/local/bin/g510ctl", "page", "4"});
    m3["G7"] = exec_action({"/usr/local/bin/g510ctl", "toast", "MUTED\nAudio Toggle"});
    m3["G8"] = exec_action({"/usr/local/bin/g510ctl", "toast", "MIC MUTED\nMic Toggle"});
    m3["G9"] = keys_action({"KEY_LEFTCTRL", "KEY_LEFTALT", "KEY_L"});
    m3["G10"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG10 Trigger"});
    m3["G11"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG11 Trigger"});
    m3["G12"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG12 Trigger"});
    m3["G13"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG13 Trigger"});
    m3["G14"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG14 Trigger"});
    m3["G15"] = exec_action({"/usr/local/bin/g510ctl", "toast", "COMM M3\nG15 Trigger"});
    add_lenny_actions(m3);
    profiles["M3"] = m3;

    return profiles;
}

std::map<std::string, std::string> default_profile_rgb() {
    return {{"M1", "#00dc00"}, {"M2", "#dc0000"}, {"M3", "#0000dc"}};
}

[[noreturn]] void bad_config(const std::string& message) {
    throw std::runtime_error("invalid config: " + message);
}

const json& require_field(const json& obj, const char* key) {
    const auto it = obj.find(key);
    if (it == obj.end()) bad_config(std::string("missing field '") + key + "'");
    return *it;
}

std::string require_string(const json& value, const char* what) {
    if (!value.is_string()) bad_config(std::string(what) + " must be a string");
    return value.get<std::string>();
}

std::uint64_t require_unsigned(const json& value, const char* what) {
    if (!value.is_number_unsigned()) bad_config(std::string(what) + " must be an unsigned integer");
    return value.get<std::uint64_t>();
}

std::int64_t require_integer(const json& value, const char* what) {
    if (!value.is_number_integer()) bad_config(std::string(what) + " must be an integer");
    return value.get<std::int64_t>();
}

std::vector<std::string> require_string_array(const json& value, const char* what) {
    if (!value.is_array()) bad_config(std::string(what) + " must be an array");
    std::vector<std::string> out;
    out.reserve(value.size());
    for (const auto& item : value) {
        if (!item.is_string()) bad_config(std::string(what) + " entries must be strings");
        out.push_back(item.get<std::string>());
    }
    return out;
}

MacroAction parse_action(const json& value) {
    if (!value.is_object()) bad_config("macro action must be an object");
    const std::string type = require_string(require_field(value, "type"), "action type");
    MacroAction action;
    if (type == "exec") {
        action.type = MacroActionType::Exec;
        action.argv = require_string_array(require_field(value, "argv"), "argv");
    } else if (type == "keys") {
        action.type = MacroActionType::Keys;
        action.keys = require_string_array(require_field(value, "keys"), "keys");
    } else if (type == "recorded") {
        action.type = MacroActionType::Recorded;
        const auto it = value.find("events");
        if (it != value.end()) {
            if (!it->is_array()) bad_config("events must be an array");
            for (const auto& item : *it) {
                if (!item.is_object()) bad_config("recorded event must be an object");
                RecordedEvent event;
                event.code = require_string(require_field(item, "code"), "recorded event code");
                const std::int64_t value = require_integer(require_field(item, "value"), "recorded event value");
                if (value < std::numeric_limits<std::int32_t>::min() ||
                    value > std::numeric_limits<std::int32_t>::max()) {
                    bad_config("recorded event value out of range");
                }
                event.value = static_cast<int>(value);
                const std::uint64_t delay = require_unsigned(require_field(item, "delay_ms"), "recorded event delay_ms");
                if (delay > 0xFFFFFFFFull) bad_config("recorded event delay_ms out of range");
                event.delay_ms = static_cast<std::uint32_t>(delay);
                action.events.push_back(std::move(event));
            }
        }
    } else {
        bad_config("unknown action type '" + type + "'");
    }
    return action;
}

std::map<std::string, MacroAction> parse_action_map(const json& value, const char* what) {
    if (!value.is_object()) bad_config(std::string(what) + " must be an object");
    std::map<std::string, MacroAction> out;
    for (auto it = value.begin(); it != value.end(); ++it) {
        out[it.key()] = parse_action(it.value());
    }
    return out;
}

}  // namespace

std::string default_config_path() {
    const char* home = std::getenv("HOME");
    if (home != nullptr) {
        return (std::filesystem::path(home) / ".config/g510s-drive/config.json").string();
    }
    return ".config/g510s-drive/config.json";
}

std::optional<std::uint16_t> parse_key_name(const std::string& name) {
    static const std::map<std::string, std::uint16_t> table = {
        {"KEY_ESC", 1},        {"KEY_1", 2},          {"KEY_2", 3},
        {"KEY_3", 4},          {"KEY_4", 5},          {"KEY_5", 6},
        {"KEY_6", 7},          {"KEY_7", 8},          {"KEY_8", 9},
        {"KEY_9", 10},         {"KEY_0", 11},         {"KEY_MINUS", 12},
        {"KEY_EQUAL", 13},     {"KEY_BACKSPACE", 14}, {"KEY_TAB", 15},
        {"KEY_Q", 16},         {"KEY_W", 17},         {"KEY_E", 18},
        {"KEY_R", 19},         {"KEY_T", 20},         {"KEY_Y", 21},
        {"KEY_U", 22},         {"KEY_I", 23},         {"KEY_O", 24},
        {"KEY_P", 25},         {"KEY_ENTER", 28},     {"KEY_LEFTCTRL", 29},
        {"KEY_A", 30},         {"KEY_S", 31},         {"KEY_D", 32},
        {"KEY_F", 33},         {"KEY_G", 34},         {"KEY_H", 35},
        {"KEY_J", 36},         {"KEY_K", 37},         {"KEY_L", 38},
        {"KEY_LEFTSHIFT", 42}, {"KEY_Z", 44},         {"KEY_X", 45},
        {"KEY_C", 46},         {"KEY_V", 47},         {"KEY_B", 48},
        {"KEY_N", 49},         {"KEY_M", 50},         {"KEY_LEFTALT", 56},
        {"KEY_SPACE", 57},     {"KEY_F1", 59},        {"KEY_F2", 60},
        {"KEY_F3", 61},        {"KEY_F4", 62},        {"KEY_F5", 63},
        {"KEY_F6", 64},        {"KEY_F7", 65},        {"KEY_F8", 66},
        {"KEY_F9", 67},        {"KEY_F10", 68},       {"KEY_F11", 87},
        {"KEY_F12", 88},       {"KEY_RIGHTCTRL", 97}, {"KEY_RIGHTALT", 100},
        {"KEY_LINEFEED", 101}, {"KEY_HOME", 102},     {"KEY_UP", 103},
        {"KEY_PAGEUP", 104},   {"KEY_LEFT", 105},     {"KEY_RIGHT", 106},
        {"KEY_END", 107},      {"KEY_DOWN", 108},     {"KEY_PAGEDOWN", 109},
        {"KEY_LEFTMETA", 125}, {"KEY_RIGHTMETA", 126},
    };
    const auto it = table.find(name);
    if (it != table.end()) return it->second;

    // Rust u16::from_str semantics: optional '+' sign, then decimal digits only.
    std::size_t pos = 0;
    if (!name.empty() && name[0] == '+') pos = 1;
    if (pos >= name.size()) return std::nullopt;
    unsigned long value = 0;
    for (std::size_t i = pos; i < name.size(); ++i) {
        const char c = name[i];
        if (c < '0' || c > '9') return std::nullopt;
        value = value * 10 + static_cast<unsigned long>(c - '0');
        if (value > 0xFFFFul) return std::nullopt;
    }
    return static_cast<std::uint16_t>(value);
}

MacroConfig MacroConfig::defaults() {
    MacroConfig config;
    config.version = 1;
    config.profiles = default_profiles();
    config.profile_rgb = default_profile_rgb();
    config.active_profile = "M1";
    config.special_actions.clear();
    config.disable_volume_roller = false;
    config.volume_debounce_ms = 80;
    return config;
}

MacroConfig load_config(const std::string& path) {
    std::string data;
    {
        std::ifstream in(path);
        if (!in) {
            throw std::runtime_error("failed to read config " + path + ": " + std::strerror(errno));
        }
        std::ostringstream buf;
        buf << in.rdbuf();
        if (buf.fail()) {
            throw std::runtime_error("failed to read config " + path);
        }
        data = buf.str();
    }

    json root;
    try {
        root = json::parse(data);
    } catch (const std::exception& e) {
        throw std::runtime_error(std::string("failed to parse config: ") + e.what());
    }
    if (!root.is_object()) {
        throw std::runtime_error("invalid config: root must be an object");
    }

    MacroConfig config = MacroConfig::defaults();
    try {
        const auto version_it = root.find("version");
        if (version_it != root.end()) {
            const std::uint64_t version = require_unsigned(*version_it, "version");
            if (version > 0xFFFFFFFFull) bad_config("version out of range");
            config.version = static_cast<std::uint32_t>(version);
        }

        const auto profiles_it = root.find("profiles");
        if (profiles_it != root.end()) {
            if (!profiles_it->is_object()) bad_config("profiles must be an object");
            std::map<std::string, std::map<std::string, MacroAction>> profiles;
            for (auto pit = profiles_it->begin(); pit != profiles_it->end(); ++pit) {
                profiles[pit.key()] = parse_action_map(pit.value(), "profile");
            }
            config.profiles = std::move(profiles);
        }

        const auto rgb_it = root.find("profile_rgb");
        if (rgb_it != root.end()) {
            if (!rgb_it->is_object()) bad_config("profile_rgb must be an object");
            std::map<std::string, std::string> rgb;
            for (auto rit = rgb_it->begin(); rit != rgb_it->end(); ++rit) {
                rgb[rit.key()] = require_string(rit.value(), "profile_rgb value");
            }
            config.profile_rgb = std::move(rgb);
        }

        const auto active_it = root.find("active_profile");
        if (active_it != root.end()) {
            config.active_profile = require_string(*active_it, "active_profile");
        }

        const auto special_it = root.find("special_actions");
        if (special_it != root.end()) {
            config.special_actions = parse_action_map(*special_it, "special_actions");
        }

        const auto roller_it = root.find("disable_volume_roller");
        if (roller_it != root.end()) {
            if (!roller_it->is_boolean()) bad_config("disable_volume_roller must be a boolean");
            config.disable_volume_roller = roller_it->get<bool>();
        }

        const auto debounce_it = root.find("volume_debounce_ms");
        if (debounce_it != root.end()) {
            config.volume_debounce_ms = require_unsigned(*debounce_it, "volume_debounce_ms");
        }
    } catch (const std::runtime_error&) {
        throw;
    } catch (const std::exception& e) {
        throw std::runtime_error(std::string("invalid config: ") + e.what());
    }

    return config;
}

void save_config(const MacroConfig& config, const std::string& path) {
    try {
        const std::filesystem::path target(path);
        const std::filesystem::path parent = target.parent_path();
        if (!parent.empty()) {
            std::filesystem::create_directories(parent);
        }

        nlohmann::ordered_json root;
        root["version"] = config.version;

        nlohmann::ordered_json profiles = nlohmann::ordered_json::object();
        for (const auto& profile_entry : config.profiles) {
            nlohmann::ordered_json profile = nlohmann::ordered_json::object();
            for (const auto& action_entry : profile_entry.second) {
                const MacroAction& action = action_entry.second;
                nlohmann::ordered_json obj = nlohmann::ordered_json::object();
                switch (action.type) {
                    case MacroActionType::Exec:
                        obj["type"] = "exec";
                        obj["argv"] = action.argv;
                        break;
                    case MacroActionType::Keys:
                        obj["type"] = "keys";
                        obj["keys"] = action.keys;
                        break;
                    case MacroActionType::Recorded: {
                        obj["type"] = "recorded";
                        nlohmann::ordered_json events = nlohmann::ordered_json::array();
                        for (const auto& ev : action.events) {
                            nlohmann::ordered_json e = nlohmann::ordered_json::object();
                            e["code"] = ev.code;
                            e["value"] = ev.value;
                            e["delay_ms"] = ev.delay_ms;
                            events.push_back(std::move(e));
                        }
                        obj["events"] = std::move(events);
                        break;
                    }
                }
                profile[action_entry.first] = std::move(obj);
            }
            profiles[profile_entry.first] = std::move(profile);
        }
        root["profiles"] = std::move(profiles);
        root["profile_rgb"] = config.profile_rgb;
        root["active_profile"] = config.active_profile;

        nlohmann::ordered_json special = nlohmann::ordered_json::object();
        for (const auto& entry : config.special_actions) {
            const MacroAction& action = entry.second;
            nlohmann::ordered_json obj = nlohmann::ordered_json::object();
            switch (action.type) {
                case MacroActionType::Exec:
                    obj["type"] = "exec";
                    obj["argv"] = action.argv;
                    break;
                case MacroActionType::Keys:
                    obj["type"] = "keys";
                    obj["keys"] = action.keys;
                    break;
                case MacroActionType::Recorded: {
                    obj["type"] = "recorded";
                    nlohmann::ordered_json events = nlohmann::ordered_json::array();
                    for (const auto& ev : action.events) {
                        nlohmann::ordered_json e = nlohmann::ordered_json::object();
                        e["code"] = ev.code;
                        e["value"] = ev.value;
                        e["delay_ms"] = ev.delay_ms;
                        events.push_back(std::move(e));
                    }
                    obj["events"] = std::move(events);
                    break;
                }
            }
            special[entry.first] = std::move(obj);
        }
        root["special_actions"] = std::move(special);
        root["disable_volume_roller"] = config.disable_volume_roller;
        root["volume_debounce_ms"] = config.volume_debounce_ms;

        std::ofstream out(target, std::ios::out | std::ios::trunc);
        if (!out) {
            throw std::runtime_error("failed to write config " + path);
        }
        out << root.dump(2);
        out.flush();
        if (!out) {
            throw std::runtime_error("failed to write config " + path);
        }
        out.close();
        if (!out) {
            throw std::runtime_error("failed to write config " + path);
        }
    } catch (const std::runtime_error&) {
        throw;
    } catch (const std::exception& e) {
        throw std::runtime_error(std::string("failed to save config: ") + e.what());
    }
}

KeyInjector::KeyInjector() {
    // Match the Rust evdev default virtual device identity (BUS_USB, vendor
    // 0x1234, product 0x5678, version 0x111). Using the G510 id (0x046d/0xc22d)
    // made the injector node sort before the real consumer device, so
    // consumer_loop grabbed the injector itself.
    constexpr std::uint16_t kVirtualVendor = 0x1234;
    constexpr std::uint16_t kVirtualProduct = 0x5678;
    constexpr std::uint16_t kVirtualVersion = 0x0111;

    fd_ = ::open("/dev/uinput", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd_ < 0) return;

    bool ok = true;
    if (::ioctl(fd_, UI_SET_EVBIT, EV_KEY) < 0) ok = false;
    for (int code = 1; ok && code <= 255; ++code) {
        if (::ioctl(fd_, UI_SET_KEYBIT, code) < 0) ok = false;
    }

    if (ok) {
        const char* dev_name = "G510s-Drive Macro Injector";
#ifdef UI_DEV_SETUP
        struct uinput_setup setup {};
        setup.id.bustype = BUS_USB;
        setup.id.vendor = kVirtualVendor;
        setup.id.product = kVirtualProduct;
        setup.id.version = kVirtualVersion;
        std::strncpy(setup.name, dev_name, UINPUT_MAX_NAME_SIZE - 1);
        if (::ioctl(fd_, UI_DEV_SETUP, &setup) < 0) {
            ok = false;
        }
#else
        struct uinput_user_dev udev {};
        std::strncpy(udev.name, dev_name, UINPUT_MAX_NAME_SIZE - 1);
        udev.id.bustype = BUS_USB;
        udev.id.vendor = kVirtualVendor;
        udev.id.product = kVirtualProduct;
        udev.id.version = kVirtualVersion;
        if (::write(fd_, &udev, sizeof(udev)) != static_cast<ssize_t>(sizeof(udev))) {
            ok = false;
        }
#endif
    }

    if (ok) {
        if (::ioctl(fd_, UI_DEV_CREATE) < 0) ok = false;
    }

    if (!ok) {
        ::close(fd_);
        fd_ = -1;
    }
}

KeyInjector::~KeyInjector() {
    if (fd_ >= 0) {
        ::ioctl(fd_, UI_DEV_DESTROY);
        ::close(fd_);
        fd_ = -1;
    }
}

KeyInjector::KeyInjector(KeyInjector&& other) noexcept : fd_(other.fd_) { other.fd_ = -1; }

KeyInjector& KeyInjector::operator=(KeyInjector&& other) noexcept {
    if (this != &other) {
        if (fd_ >= 0) {
            ::ioctl(fd_, UI_DEV_DESTROY);
            ::close(fd_);
        }
        fd_ = other.fd_;
        other.fd_ = -1;
    }
    return *this;
}

void KeyInjector::emit_combo(const std::vector<std::uint16_t>& codes) {
    if (fd_ < 0) return;
    std::vector<struct input_event> events;
    events.reserve(codes.size() + 1);
    for (std::uint16_t code : codes) {
        struct input_event ev {};
        ev.type = EV_KEY;
        ev.code = code;
        ev.value = 1;
        events.push_back(ev);
    }
    struct input_event syn {};
    syn.type = EV_SYN;
    syn.code = SYN_REPORT;
    syn.value = 0;
    events.push_back(syn);
    const std::size_t press_bytes = events.size() * sizeof(struct input_event);
    if (::write(fd_, events.data(), press_bytes) != static_cast<ssize_t>(press_bytes)) {
        report_uinput_error("emit_combo press");
    }

    std::this_thread::sleep_for(std::chrono::milliseconds(20));

    std::vector<struct input_event> release_events;
    release_events.reserve(codes.size() + 1);
    for (auto it = codes.rbegin(); it != codes.rend(); ++it) {
        struct input_event ev {};
        ev.type = EV_KEY;
        ev.code = *it;
        ev.value = 0;
        release_events.push_back(ev);
    }
    release_events.push_back(syn);
    const std::size_t release_bytes = release_events.size() * sizeof(struct input_event);
    if (::write(fd_, release_events.data(), release_bytes) != static_cast<ssize_t>(release_bytes)) {
        report_uinput_error("emit_combo release");
    }
}

void KeyInjector::emit_key(std::uint16_t code, int value) {
    if (fd_ < 0) return;
    struct input_event events[2] {};
    events[0].type = EV_KEY;
    events[0].code = code;
    events[0].value = value;
    events[1].type = EV_SYN;
    events[1].code = SYN_REPORT;
    events[1].value = 0;
    if (::write(fd_, events, sizeof(events)) != static_cast<ssize_t>(sizeof(events))) {
        report_uinput_error("emit_key");
    }
}

MacroEngine MacroEngine::with_config(MacroConfig config, std::optional<std::string> config_path) {
    const std::string initial = is_valid_profile(config.active_profile) ? config.active_profile : "M1";
    MacroEngine engine;
    engine.config = std::move(config);
    engine.config_path = std::move(config_path);
    engine.active_profile = initial;
    engine.mr_armed = false;
    engine.recording_key = std::nullopt;
    engine.activate_profile(initial);
    return engine;
}

void MacroEngine::activate_profile(const std::string& profile) {
    if (!is_valid_profile(profile)) return;
    active_profile = profile;
    config.active_profile = profile;

    const std::uint8_t num = static_cast<std::uint8_t>(profile.size() > 1 && profile[1] >= '1' && profile[1] <= '3'
                                                              ? profile[1] - '0'
                                                              : 1);
    try {
        set_profile(num);
    } catch (...) {
    }

    const auto rgb_it = config.profile_rgb.find(profile);
    if (rgb_it != config.profile_rgb.end()) {
        try {
            set_rgb(rgb_it->second, 255, "live");
        } catch (...) {
        }
        try {
            set_rgb(rgb_it->second, 255, "power-on");
        } catch (...) {
        }
    }

    if (config_path.has_value()) {
        try {
            save_config(config, *config_path);
        } catch (...) {
        }
    }
    std::fprintf(stderr, "[g510ctl] Active profile: %s\n", profile.c_str());
}

std::optional<std::string> MacroEngine::toggle_mr() {
    if (mr_armed || recording_key.has_value()) {
        mr_armed = false;
        const std::optional<std::string> target = recording_key;
        recording_key.reset();
        try {
            set_indicator("MR", false);
        } catch (...) {
        }
        std::fprintf(stderr, "[g510ctl] MR recording cleared\n");
        if (target.has_value()) {
            return "SAVED " + *target;
        }
        return std::nullopt;
    }
    mr_armed = true;
    try {
        set_indicator("MR", true);
    } catch (...) {
    }
    std::fprintf(stderr, "[g510ctl] MR armed: press G1-G18 to assign\n");
    return std::string("MR ARMED\nPress G1-G18");
}

void MacroEngine::execute_action(const MacroAction& action) {
    switch (action.type) {
        case MacroActionType::Exec: {
            if (action.argv.empty()) return;
            spawn_detached(action.argv);
            return;
        }
        case MacroActionType::Keys: {
            std::vector<std::uint16_t> codes;
            for (const auto& key : action.keys) {
                const auto code = parse_key_name(key);
                if (code.has_value()) codes.push_back(*code);
            }
            if (!codes.empty()) {
                injector.emit_combo(codes);
            }
            return;
        }
        case MacroActionType::Recorded: {
            for (const auto& ev : action.events) {
                const auto code = parse_key_name(ev.code);
                if (!code.has_value()) continue;
                if (ev.delay_ms > 0) {
                    std::this_thread::sleep_for(std::chrono::milliseconds(ev.delay_ms));
                }
                injector.emit_combo({*code});
            }
            return;
        }
    }
}

void MacroEngine::handle_key(const std::string& key_name) {
    if (is_valid_profile(key_name)) {
        activate_profile(key_name);
        return;
    }
    if (key_name == "MR") {
        (void)toggle_mr();
        return;
    }
    if (mr_armed && !key_name.empty() && key_name[0] == 'G') {
        mr_armed = false;
        recording_key = key_name;
        std::fprintf(stderr, "[g510ctl] Assigned %s for MR recording\n", key_name.c_str());
        return;
    }
    const auto profile_it = config.profiles.find(active_profile);
    if (profile_it != config.profiles.end()) {
        const auto action_it = profile_it->second.find(key_name);
        if (action_it != profile_it->second.end()) {
            execute_action(action_it->second);
            return;
        }
    }
    const auto special_it = config.special_actions.find(key_name);
    if (special_it != config.special_actions.end()) {
        execute_action(special_it->second);
        return;
    }
    if (!key_name.empty() && key_name[0] == 'L') {
        std::fprintf(stderr, "[g510ctl] LCD button %s pressed\n", key_name.c_str());
    }
}

}  // namespace g510
