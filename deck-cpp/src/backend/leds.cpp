#include "leds.h"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

namespace g510 {
namespace {

namespace fs = std::filesystem;

std::string base_root(const std::optional<std::string>& root) {
    return root.value_or(SYSFS_LEDS);
}

std::string trim(const std::string& s) {
    std::size_t begin = 0;
    while (begin < s.size() && std::isspace(static_cast<unsigned char>(s[begin]))) ++begin;
    std::size_t end = s.size();
    while (end > begin && std::isspace(static_cast<unsigned char>(s[end - 1]))) --end;
    return s.substr(begin, end - begin);
}

std::string read_file(const fs::path& path) {
    std::ifstream in(path);
    if (!in) {
        throw std::runtime_error("failed to read " + path.string());
    }
    std::ostringstream out;
    out << in.rdbuf();
    return out.str();
}

void write_attr(const fs::path& led, const std::string& attribute, const std::string& value) {
    const fs::path target = led / attribute;
    std::ofstream out(target, std::ios::out | std::ios::trunc);
    if (!out) {
        throw std::runtime_error("failed to write " + target.string());
    }
    out << value << '\n';
    out.flush();
    if (!out) {
        throw std::runtime_error("failed to write " + target.string());
    }
    out.close();
    if (!out) {
        throw std::runtime_error("failed to write " + target.string());
    }
}

std::string led_name_for_target(const std::string& target) {
    if (target == "live") return KBD_BACKLIGHT;
    if (target == "power-on") return POWER_ON_BACKLIGHT;
    return target;
}

std::optional<bool> read_indicator(const std::string& name, const std::optional<std::string>& root) {
    try {
        const fs::path led = resolve_led(name, root);
        const std::string val = read_file(led / "brightness");
        return trim(val) == "1";
    } catch (...) {
        return std::nullopt;
    }
}

}  // namespace

std::string resolve_led(const std::string& name, const std::optional<std::string>& root) {
    const fs::path base = base_root(root);
    const fs::path direct = base / name;
    std::error_code ec;
    if (fs::is_directory(direct, ec)) {
        return direct.string();
    }

    const std::string prefix = name + "-";
    std::vector<fs::path> matches;
    if (fs::is_directory(base, ec)) {
        for (const auto& entry : fs::directory_iterator(base, fs::directory_options::skip_permission_denied, ec)) {
            const fs::path& p = entry.path();
            std::error_code ec2;
            if (!fs::is_directory(p, ec2)) continue;
            const std::string fname = p.filename().string();
            if (fname.rfind(prefix, 0) == 0) {
                matches.push_back(p);
            }
        }
    }

    if (matches.size() == 1) {
        return matches[0].string();
    }
    if (matches.size() > 1) {
        throw std::runtime_error("ambiguous LED devices for " + name);
    }
    throw std::runtime_error(name + " unavailable under " + base.string());
}

std::array<std::uint8_t, 3> parse_hex_color(const std::string& hex_str) {
    std::string s = trim(hex_str);
    while (!s.empty() && s[0] == '#') s.erase(s.begin());
    if (s.size() != 6) {
        throw std::invalid_argument("RGB color must be in 6-digit hex format (#RRGGBB)");
    }
    for (char c : s) {
        if (!std::isxdigit(static_cast<unsigned char>(c))) {
            throw std::invalid_argument("RGB color must be in 6-digit hex format (#RRGGBB)");
        }
    }
    auto byte_at = [&s](std::size_t offset) -> std::uint8_t {
        return static_cast<std::uint8_t>(std::stoul(s.substr(offset, 2), nullptr, 16));
    };
    return {byte_at(0), byte_at(2), byte_at(4)};
}

RgbState read_rgb(const std::string& target, const std::optional<std::string>& root) {
    const std::string led_name = led_name_for_target(target);
    const fs::path led = resolve_led(led_name, root);

    const std::string multi_raw = read_file(led / "multi_intensity");
    std::istringstream iss(multi_raw);
    std::vector<std::uint8_t> levels;
    std::string token;
    while (iss >> token) {
        try {
            std::size_t consumed = 0;
            const int parsed = std::stoi(token, &consumed, 10);
            if (consumed != token.size() || parsed < 0 || parsed > 255) continue;
            levels.push_back(static_cast<std::uint8_t>(parsed));
        } catch (...) {
            continue;
        }
    }

    if (levels.size() != 3) {
        throw std::runtime_error("unsupported multi_intensity layout: " + multi_raw);
    }

    std::uint8_t brightness = 0;
    try {
        const std::string raw = trim(read_file(led / "brightness"));
        std::size_t consumed = 0;
        const int parsed = std::stoi(raw, &consumed, 10);
        if (consumed == raw.size() && parsed >= 0 && parsed <= 255) {
            brightness = static_cast<std::uint8_t>(parsed);
        }
    } catch (const std::runtime_error&) {
        throw;
    } catch (...) {
        brightness = 0;
    }

    std::uint8_t max_brightness = 255;
    try {
        const std::string raw = trim(read_file(led / "max_brightness"));
        std::size_t consumed = 0;
        const int parsed = std::stoi(raw, &consumed, 10);
        if (consumed == raw.size() && parsed >= 0 && parsed <= 255) {
            max_brightness = static_cast<std::uint8_t>(parsed);
        }
    } catch (const std::runtime_error&) {
        throw;
    } catch (...) {
        max_brightness = 255;
    }

    char buf[8];
    std::snprintf(buf, sizeof(buf), "#%02x%02x%02x", levels[0], levels[1], levels[2]);
    return RgbState{std::string(buf), brightness, max_brightness, led.string()};
}

RgbState set_rgb(const std::string& color_hex, std::uint8_t brightness, const std::string& target,
                 const std::optional<std::string>& root) {
    const std::array<std::uint8_t, 3> rgb = parse_hex_color(color_hex);
    const std::string led_name = led_name_for_target(target);
    const fs::path led = resolve_led(led_name, root);

    write_attr(led, "multi_intensity",
               std::to_string(rgb[0]) + " " + std::to_string(rgb[1]) + " " + std::to_string(rgb[2]));
    write_attr(led, "brightness", std::to_string(static_cast<unsigned>(brightness)));

    return read_rgb(target, root);
}

void set_profile(std::uint8_t profile, const std::optional<std::string>& root) {
    if (profile < 1 || profile > 3) {
        throw std::invalid_argument("profile must be 1, 2, or 3");
    }
    for (std::uint8_t n = 1; n <= 3; ++n) {
        const std::string name = std::string(PRESET_PREFIX) + std::to_string(static_cast<unsigned>(n));
        try {
            const fs::path led = resolve_led(name, root);
            write_attr(led, "brightness", n == profile ? "1" : "0");
        } catch (...) {
            // Per-LED errors are ignored.
        }
    }
}

void set_indicator(const std::string& name, bool enabled, const std::optional<std::string>& root) {
    std::string led_name;
    if (name == "MR") {
        led_name = MR_LED;
    } else if (name == "M1") {
        led_name = std::string(PRESET_PREFIX) + "1";
    } else if (name == "M2") {
        led_name = std::string(PRESET_PREFIX) + "2";
    } else if (name == "M3") {
        led_name = std::string(PRESET_PREFIX) + "3";
    } else {
        led_name = name;
    }
    const fs::path led = resolve_led(led_name, root);
    write_attr(led, "brightness", enabled ? "1" : "0");
}

LedSnapshot snapshot(const std::optional<std::string>& root) {
    LedSnapshot snap;
    try {
        snap.live_rgb = read_rgb("live", root);
    } catch (...) {
        snap.live_rgb = std::nullopt;
    }
    try {
        snap.power_on_rgb = read_rgb("power-on", root);
    } catch (...) {
        snap.power_on_rgb = std::nullopt;
    }
    snap.m1 = read_indicator(std::string(PRESET_PREFIX) + "1", root);
    snap.m2 = read_indicator(std::string(PRESET_PREFIX) + "2", root);
    snap.m3 = read_indicator(std::string(PRESET_PREFIX) + "3", root);
    snap.mr = read_indicator(MR_LED, root);
    return snap;
}

}  // namespace g510
