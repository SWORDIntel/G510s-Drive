#pragma once

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

namespace g510 {

std::string default_config_path();
std::optional<std::uint16_t> parse_key_name(const std::string& name);

struct RecordedEvent {
    std::string code;
    int value = 0;
    std::uint32_t delay_ms = 0;
};

enum class MacroActionType { Exec, Keys, Recorded };

struct MacroAction {
    MacroActionType type = MacroActionType::Exec;
    std::vector<std::string> argv;
    std::vector<std::string> keys;
    std::vector<RecordedEvent> events;
};

struct MacroConfig {
    std::uint32_t version = 1;
    std::map<std::string, std::map<std::string, MacroAction>> profiles;
    std::map<std::string, std::string> profile_rgb;
    std::string active_profile = "M1";
    std::map<std::string, MacroAction> special_actions;
    bool disable_volume_roller = false;
    std::uint64_t volume_debounce_ms = 80;

    static MacroConfig defaults();
};

// Throws std::runtime_error on read/parse errors.
MacroConfig load_config(const std::string& path);
// Throws std::runtime_error on write errors.
void save_config(const MacroConfig& config, const std::string& path);

// uinput virtual keyboard named "G510s-Drive Macro Injector". Methods are
// no-ops if /dev/uinput cannot be opened.
class KeyInjector {
public:
    KeyInjector();
    ~KeyInjector();
    KeyInjector(const KeyInjector&) = delete;
    KeyInjector& operator=(const KeyInjector&) = delete;
    KeyInjector(KeyInjector&& other) noexcept;
    KeyInjector& operator=(KeyInjector&& other) noexcept;

    void emit_combo(const std::vector<std::uint16_t>& codes);
    void emit_key(std::uint16_t code, int value);

private:
    int fd_ = -1;
};

class MacroEngine {
public:
    MacroConfig config;
    std::string active_profile = "M1";
    std::optional<std::string> config_path;
    KeyInjector injector;
    bool mr_armed = false;
    std::optional<std::string> recording_key;

    static MacroEngine with_config(MacroConfig config,
                                   std::optional<std::string> config_path = std::nullopt);
    void activate_profile(const std::string& profile);
    std::optional<std::string> toggle_mr();
    void execute_action(const MacroAction& action);
    void handle_key(const std::string& key_name);
};

}  // namespace g510
