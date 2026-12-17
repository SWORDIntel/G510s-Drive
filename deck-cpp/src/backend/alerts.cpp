#include "alerts.h"

#include <chrono>
#include <cmath>
#include <limits>
#include <stdexcept>
#include <string>
#include <thread>

#include "leds.h"

namespace g510 {
namespace {

std::string require_string(const nlohmann::json& obj, const char* key, const std::string& fallback) {
    const auto it = obj.find(key);
    if (it == obj.end()) return fallback;
    if (!it->is_string()) {
        throw std::invalid_argument(std::string("alert field '") + key + "' must be a string");
    }
    return it->get<std::string>();
}

}  // namespace

RgbAlert RgbAlert::flash(std::string color, std::uint32_t times) {
    RgbAlert alert;
    alert.type = Type::Flash;
    alert.color = std::move(color);
    alert.times = times;
    return alert;
}

RgbAlert RgbAlert::pulse(std::string color, float duration) {
    RgbAlert alert;
    alert.type = Type::Pulse;
    alert.color = std::move(color);
    alert.duration = duration;
    return alert;
}

RgbAlert parse_alert_json(const nlohmann::json& value) {
    if (!value.is_object()) {
        throw std::invalid_argument("alert must be a JSON object");
    }
    const auto type_it = value.find("type");
    if (type_it == value.end() || !type_it->is_string()) {
        throw std::invalid_argument("alert missing string 'type'");
    }
    const std::string type = type_it->get<std::string>();

    if (type == "flash") {
        const std::string color = require_string(value, "color", "#ff0000");
        std::uint32_t times = 3;
        const auto times_it = value.find("times");
        if (times_it != value.end()) {
            if (!times_it->is_number_unsigned()) {
                throw std::invalid_argument("alert field 'times' must be an unsigned integer");
            }
            const std::uint64_t raw_times = times_it->get<std::uint64_t>();
            if (raw_times > std::numeric_limits<std::uint32_t>::max()) {
                throw std::invalid_argument("alert field 'times' out of range");
            }
            times = static_cast<std::uint32_t>(raw_times);
        }
        return RgbAlert::flash(color, times);
    }
    if (type == "pulse") {
        const std::string color = require_string(value, "color", "#00ffff");
        float duration = 3.0f;
        const auto dur_it = value.find("duration");
        if (dur_it != value.end()) {
            if (!dur_it->is_number()) {
                throw std::invalid_argument("alert field 'duration' must be a number");
            }
            duration = dur_it->get<float>();
        }
        return RgbAlert::pulse(color, duration);
    }
    throw std::invalid_argument("unknown alert type: " + type);
}

void run_flash_alert(const std::string& color, std::uint32_t times, const std::string& restore_color) {
    std::uint32_t count = times;
    if (count < 1) count = 1;
    if (count > 10) count = 10;
    for (std::uint32_t i = 0; i < count; ++i) {
        try {
            set_rgb(color, 255, "live");
        } catch (...) {
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(150));
        try {
            set_rgb(color, 10, "live");
        } catch (...) {
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(150));
    }
    try {
        set_rgb(restore_color, 255, "live");
    } catch (...) {
    }
}

void run_pulse_alert(const std::string& color, float duration_secs, const std::string& restore_color) {
    float duration = duration_secs;
    if (!(duration >= 0.5f)) duration = 0.5f;  // also normalizes NaN
    if (duration > 30.0f) duration = 30.0f;
    const auto start = std::chrono::steady_clock::now();
    try {
        set_rgb(color, 255, "live");
    } catch (...) {
    }

    float phase = 0.0f;
    while (true) {
        const auto elapsed = std::chrono::duration<float>(std::chrono::steady_clock::now() - start).count();
        if (!(elapsed < duration)) break;
        const float wave = (std::sin(phase) * 0.5f + 0.5f) * 215.0f + 40.0f;
        const std::uint8_t brightness = static_cast<std::uint8_t>(std::lround(wave));
        try {
            set_rgb(color, brightness, "live");
        } catch (...) {
        }
        phase += 0.25f;
        std::this_thread::sleep_for(std::chrono::milliseconds(40));
    }

    try {
        set_rgb(restore_color, 255, "live");
    } catch (...) {
    }
}

}  // namespace g510
