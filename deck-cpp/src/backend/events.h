#pragma once

#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace g510 {

inline constexpr std::uint16_t USB_VENDOR = 0x046d;
inline constexpr std::uint16_t USB_PRODUCTS[2] = {0xc22d, 0xc22e};

struct G510Key {
    enum class Kind { G, Profile, Mr, LcdMenu, Media, Other };
    Kind kind = Kind::Other;
    int number = 0;
    std::string text;  // Media / Other name

    std::string name() const;
};

std::optional<G510Key> key_from_code(std::uint16_t code);

struct KeyEvent {
    std::uint16_t type = 0;
    std::uint16_t code = 0;
    std::int32_t value = 0;
};

struct InputDevice {
    int fd = -1;
    std::string path;

    InputDevice() = default;
    ~InputDevice();
    InputDevice(const InputDevice&) = delete;
    InputDevice& operator=(const InputDevice&) = delete;
    InputDevice(InputDevice&& other) noexcept;
    InputDevice& operator=(InputDevice&& other) noexcept;
    void close();
};

// Opens the matching /dev/input/event* node (O_RDWR|O_NONBLOCK) and returns it.
std::optional<InputDevice> find_gaming_device();
std::optional<InputDevice> find_consumer_device();

// EVIOCGRAB (throws std::runtime_error on failure).
void grab_device(int fd);

// Reads all currently available input_event records; converts them to KeyEvent.
// Throws std::runtime_error on read error/EOF; empty vector is normal.
std::vector<KeyEvent> read_input_events(int fd);

}  // namespace g510
