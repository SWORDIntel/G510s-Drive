#pragma once

#include <array>
#include <cstdint>

namespace g510 {

inline constexpr int WIDTH = 160;
inline constexpr int HEIGHT = 43;
inline constexpr int PACKET_LEN = 992;
inline constexpr int DATA_LEN = 960;  // 6 blocks * 160 columns

struct Framebuffer {
    std::array<bool, WIDTH * HEIGHT> pixels{};

    void clear();
    void set_pixel(int x, int y, bool on = true);
    bool get_pixel(int x, int y) const;

    // Packs the 160x43 framebuffer into the 992-byte G510 HID Output Report 3.
    // Byte 0 = 0x03, bytes 1..31 = 0, bytes 32..991 = 6 vertical blocks of
    // 8 pixels across 160 columns; bit 0 is the top pixel of each block.
    std::array<std::uint8_t, PACKET_LEN> pack_report(bool invert) const;
};

}  // namespace g510
