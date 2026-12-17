#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>

#include "framebuffer.h"

namespace g510 {

inline constexpr const char* DEFAULT_LCD_DEVICE = "/dev/g510-lcd";
inline constexpr std::uint16_t TRANSPORT_USB_VENDOR = 0x046d;
inline constexpr std::uint16_t TRANSPORT_USB_PRODUCTS[2] = {0xc22d, 0xc22e};

// Locates the G510 LCD hidraw device node (/dev/g510-lcd, else scans
// /sys/class/hidraw for Logitech G510 :1.1).
std::optional<std::string> find_hidraw_device();

class Transport {
public:
    Transport() = default;
    ~Transport();
    Transport(const Transport&) = delete;
    Transport& operator=(const Transport&) = delete;
    Transport(Transport&& other) noexcept;
    Transport& operator=(Transport&& other) noexcept;

    // Throws std::runtime_error on failure.
    static Transport open();
    static Transport open_path(const std::string& path);

    const std::string& path() const { return path_; }
    bool valid() const { return fd_ >= 0; }

    std::size_t write_report(const std::array<std::uint8_t, PACKET_LEN>& report);
    std::size_t write_framebuffer(const Framebuffer& fb, bool invert);

private:
    int fd_ = -1;
    std::string path_;
};

}  // namespace g510
