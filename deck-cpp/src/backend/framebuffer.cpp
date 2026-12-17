#include "framebuffer.h"

namespace g510 {

void Framebuffer::clear() { pixels.fill(false); }

void Framebuffer::set_pixel(int x, int y, bool on) {
    if (x >= 0 && x < WIDTH && y >= 0 && y < HEIGHT) {
        pixels[static_cast<std::size_t>(y) * WIDTH + static_cast<std::size_t>(x)] = on;
    }
}

bool Framebuffer::get_pixel(int x, int y) const {
    if (x >= 0 && x < WIDTH && y >= 0 && y < HEIGHT) {
        return pixels[static_cast<std::size_t>(y) * WIDTH + static_cast<std::size_t>(x)];
    }
    return false;
}

std::array<std::uint8_t, PACKET_LEN> Framebuffer::pack_report(bool invert) const {
    std::array<std::uint8_t, PACKET_LEN> report{};
    report[0] = 0x03;

    std::size_t offset = 32;
    for (int block = 0; block < 6; ++block) {
        for (int x = 0; x < WIDTH; ++x) {
            std::uint8_t value = 0;
            for (int bit = 0; bit < 8; ++bit) {
                const int y = block * 8 + bit;
                if (y < HEIGHT) {
                    const bool is_on = get_pixel(x, y);
                    const bool active = invert ? !is_on : is_on;
                    if (active) value |= static_cast<std::uint8_t>(1u << bit);
                }
            }
            report[offset++] = value;
        }
    }
    return report;
}

}  // namespace g510
