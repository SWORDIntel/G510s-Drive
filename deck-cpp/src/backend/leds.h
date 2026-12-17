#pragma once

#include <array>
#include <cstdint>
#include <optional>
#include <string>

namespace g510 {

inline constexpr const char* SYSFS_LEDS = "/sys/class/leds";
inline constexpr const char* KBD_BACKLIGHT = "g15::kbd_backlight";
inline constexpr const char* POWER_ON_BACKLIGHT = "g15::power_on_backlight_val";
inline constexpr const char* MR_LED = "g15::macro_record";
inline constexpr const char* PRESET_PREFIX = "g15::macro_preset";

struct RgbState {
    std::string hex;
    std::uint8_t brightness = 0;
    std::uint8_t max_brightness = 255;
    std::string led_path;
};

struct LedSnapshot {
    std::optional<RgbState> live_rgb;
    std::optional<RgbState> power_on_rgb;
    std::optional<bool> m1;
    std::optional<bool> m2;
    std::optional<bool> m3;
    std::optional<bool> mr;
};

// Resolves an LED directory, including a unique "name-*" device suffix.
// Throws std::runtime_error if missing or ambiguous.
std::string resolve_led(const std::string& name, const std::optional<std::string>& root = std::nullopt);

// Throws std::invalid_argument on malformed hex.
std::array<std::uint8_t, 3> parse_hex_color(const std::string& hex_str);

// target is "live", "power-on", or an explicit LED name. Throws on error.
RgbState read_rgb(const std::string& target, const std::optional<std::string>& root = std::nullopt);
RgbState set_rgb(const std::string& color_hex, std::uint8_t brightness, const std::string& target,
                 const std::optional<std::string>& root = std::nullopt);

void set_profile(std::uint8_t profile, const std::optional<std::string>& root = std::nullopt);
void set_indicator(const std::string& name, bool enabled,
                   const std::optional<std::string>& root = std::nullopt);

LedSnapshot snapshot(const std::optional<std::string>& root = std::nullopt);

}  // namespace g510
