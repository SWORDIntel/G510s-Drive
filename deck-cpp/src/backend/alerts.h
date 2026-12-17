#pragma once

#include <cstdint>
#include <string>

#include <nlohmann/json.hpp>

namespace g510 {

struct RgbAlert {
    enum class Type { Flash, Pulse };
    Type type = Type::Flash;
    std::string color = "#ff0000";
    std::uint32_t times = 3;
    float duration = 2.5f;

    static RgbAlert flash(std::string color = "#ff0000", std::uint32_t times = 3);
    static RgbAlert pulse(std::string color = "#00ffff", float duration = 3.0f);
};

// Parses {"type":"flash"|"pulse", ...} with Rust-compatible defaults.
// Throws std::invalid_argument on malformed/unknown type.
RgbAlert parse_alert_json(const nlohmann::json& value);

void run_flash_alert(const std::string& color, std::uint32_t times, const std::string& restore_color);
void run_pulse_alert(const std::string& color, float duration_secs, const std::string& restore_color);

}  // namespace g510
