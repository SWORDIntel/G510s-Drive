#include "render.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <string>
#include <vector>

#include "font6x10.h"

namespace g510 {
namespace {

void fill_rect(Framebuffer& fb, int x, int y, int w, int h) {
    if (w <= 0 || h <= 0) return;
    for (int dy = 0; dy < h; ++dy) {
        for (int dx = 0; dx < w; ++dx) {
            fb.set_pixel(x + dx, y + dy, true);
        }
    }
}

// 1px stroke on the perimeter of [x, x+w) x [y, y+h), matching
// embedded-graphics Rectangle + PrimitiveStyle stroke_width(1).
void stroke_rect(Framebuffer& fb, int x, int y, int w, int h) {
    if (w <= 0 || h <= 0) return;
    for (int dx = 0; dx < w; ++dx) {
        fb.set_pixel(x + dx, y, true);
        fb.set_pixel(x + dx, y + h - 1, true);
    }
    for (int dy = 0; dy < h; ++dy) {
        fb.set_pixel(x, y + dy, true);
        fb.set_pixel(x + w - 1, y + dy, true);
    }
}

// Decode a UTF-8 byte sequence into a single codepoint. Returns the number of
// bytes consumed (at least 1); invalid bytes consume 1 and yield U+FFFD.
std::size_t decode_utf8(const std::string& s, std::size_t i, std::uint32_t& cp) {
    const unsigned char b0 = static_cast<unsigned char>(s[i]);
    if (b0 < 0x80) {
        cp = b0;
        return 1;
    }
    std::size_t len = 0;
    std::uint32_t value = 0;
    if ((b0 & 0xE0) == 0xC0) {
        len = 2;
        value = b0 & 0x1Fu;
    } else if ((b0 & 0xF0) == 0xE0) {
        len = 3;
        value = b0 & 0x0Fu;
    } else if ((b0 & 0xF8) == 0xF0) {
        len = 4;
        value = b0 & 0x07u;
    } else {
        cp = 0xFFFD;
        return 1;
    }
    if (i + len > s.size()) {
        cp = 0xFFFD;
        return 1;
    }
    for (std::size_t k = 1; k < len; ++k) {
        const unsigned char b = static_cast<unsigned char>(s[i + k]);
        if ((b & 0xC0) != 0x80) {
            cp = 0xFFFD;
            return 1;
        }
        value = (value << 6) | (b & 0x3Fu);
    }
    cp = value;
    return len;
}

// Mirrors Rust str::chars().take(n).collect::<String>().
std::string truncate_chars(const std::string& s, std::size_t limit) {
    std::size_t i = 0;
    std::size_t count = 0;
    while (i < s.size() && count < limit) {
        std::uint32_t cp = 0;
        i += decode_utf8(s, i, cp);
        ++count;
    }
    return s.substr(0, i);
}

// Mirrors Rust str::lines(): split on '\n', strip trailing '\r', and no
// trailing empty line after a final '\n'.
std::vector<std::string> rust_lines(const std::string& s) {
    std::vector<std::string> out;
    std::size_t start = 0;
    while (start < s.size()) {
        const std::size_t nl = s.find('\n', start);
        std::string line = (nl == std::string::npos) ? s.substr(start)
                                                     : s.substr(start, nl - start);
        if (!line.empty() && line.back() == '\r') line.pop_back();
        out.push_back(std::move(line));
        if (nl == std::string::npos) break;
        start = nl + 1;
    }
    return out;
}

std::size_t char_count(const std::string& s) {
    std::size_t i = 0;
    std::size_t count = 0;
    while (i < s.size()) {
        std::uint32_t cp = 0;
        i += decode_utf8(s, i, cp);
        ++count;
    }
    return count;
}

// Rust format width counts Unicode scalar values, not bytes.
std::string pad_left(const std::string& s, std::size_t width) {
    const std::size_t len = char_count(s);
    if (len >= width) return s;
    return std::string(width - len, ' ') + s;
}

std::string pad_right(const std::string& s, std::size_t width) {
    const std::size_t len = char_count(s);
    if (len >= width) return s;
    return s + std::string(width - len, ' ');
}

std::string fmt_float(float v, int precision) {
    char buf[64];
    std::snprintf(buf, sizeof(buf), "%.*f", precision, static_cast<double>(v));
    return std::string(buf);
}

void draw_line_text(Framebuffer& fb, const std::string& text, int x, int y) {
    int cursor_x = x;
    int cursor_y = y;
    std::size_t i = 0;
    while (i < text.size()) {
        std::uint32_t cp = 0;
        i += decode_utf8(text, i, cp);
        if (cp == '\n') {
            cursor_x = x;
            cursor_y += 10;
            continue;
        }
        const int glyph = (cp >= 0x20 && cp <= 0x7f) ? static_cast<int>(cp) - 0x20 : 31;
        const int top = cursor_y - FONT_BASELINE;
        for (int row = 0; row < FONT_HEIGHT; ++row) {
            const std::uint8_t bits = FONT_6X10_GLYPHS[glyph][row];
            for (int col = 0; col < FONT_WIDTH; ++col) {
                if ((bits >> col) & 1u) {
                    fb.set_pixel(cursor_x + col, top + row, true);
                }
            }
        }
        cursor_x += FONT_WIDTH;
    }
}

}  // namespace

void draw_text(Framebuffer& fb, int x, int y, const std::string& text) {
    draw_line_text(fb, text, x, y);
}

void draw_bar(Framebuffer& fb, int x, int y, int width, float pct) {
    stroke_rect(fb, x, y, width, 8);

    const float clamped = std::clamp(pct, 0.0f, 100.0f);
    const float inner = std::round(static_cast<float>(std::max(0, width - 4)) * (clamped / 100.0f));
    if (inner > 0.0f) {
        fill_rect(fb, x + 2, y + 2, static_cast<int>(inner), 4);
    }
}

void render_header(Framebuffer& fb, int page_idx, int total_pages, const std::string& title,
                   const std::string& clock) {
    const int total = total_pages == 0 ? 1 : total_pages;
    const std::string header_str =
        "[" + std::to_string(page_idx + 1) + "/" + std::to_string(total) + ":" + title + "]";
    draw_text(fb, 1, 8, header_str);
    draw_text(fb, 128, 8, clock);
}

void render_system_screen(Framebuffer& fb, int page_idx, int total_pages, float cpu_pct,
                          float mem_pct, std::optional<std::uint32_t> temp_c, float mem_total_gb,
                          const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, "SYS", clock);

    draw_text(fb, 1, 21, "CPU");
    draw_bar(fb, 24, 14, 64, cpu_pct);
    std::string temp_str;
    if (temp_c.has_value()) {
        temp_str = pad_left(fmt_float(cpu_pct, 0), 3) + "% " +
                   pad_left(std::to_string(temp_c.value()), 4) + "C";
    } else {
        temp_str = pad_left(fmt_float(cpu_pct, 0), 3) + "%";
    }
    draw_text(fb, 94, 21, temp_str);

    draw_text(fb, 1, 37, "RAM");
    draw_bar(fb, 24, 30, 64, mem_pct);
    const std::string mem_str = pad_left(fmt_float(mem_pct, 0), 3) + "% " +
                                pad_left(fmt_float(mem_total_gb, 1), 5) + "G";
    draw_text(fb, 94, 37, mem_str);
}

void render_network_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& iface,
                           const std::string& ip, float rx_kbs, float tx_kbs, bool vpn_active,
                           const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, "NET", clock);

    const std::string vpn_str = vpn_active ? "VPN:UP" : "VPN:--";
    const std::string row1 = "IF: " + pad_right(iface, 7) + " " + vpn_str;
    draw_text(fb, 1, 19, row1);

    const std::string row2 = "IP: " + ip;
    draw_text(fb, 1, 30, row2);

    std::string row3 = "\xE2\x96\xBC";  // U+25BC BLACK DOWN-POINTING TRIANGLE
    row3 += pad_left(fmt_float(rx_kbs, 1), 5);
    row3 += "K/s  ";
    row3 += "\xE2\x96\xB2";  // U+25B2 BLACK UP-POINTING TRIANGLE
    row3 += pad_left(fmt_float(tx_kbs, 1), 5);
    row3 += "K/s";
    draw_text(fb, 1, 41, row3);
}

void render_security_screen(Framebuffer& fb, int page_idx, int total_pages, std::uint32_t failed_ssh,
                            std::uint32_t vms, std::uint32_t containers, const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, "SEC", clock);

    const std::string row1 =
        "SSH FAILS (1h): " + pad_left(std::to_string(failed_ssh), 3);
    draw_text(fb, 1, 19, row1);

    const std::string row2 = "VMS: " + pad_right(std::to_string(vms), 2) + "  DOCKER: " +
                             pad_right(std::to_string(containers), 3);
    draw_text(fb, 1, 30, row2);

    const char* status = failed_ssh > 5 ? "ALERT: UNUSUAL AUTH" : "WORKBENCH SECURE";
    draw_text(fb, 1, 41, status);
}

void render_media_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& status,
                         const std::string& artist, const std::string& title,
                         const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, "MEDIA", clock);

    draw_text(fb, 1, 19, "STATUS: " + status);
    draw_text(fb, 1, 30, truncate_chars(artist, 25));
    draw_text(fb, 1, 41, truncate_chars(title, 25));
}

void render_agent_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& state,
                         const std::string& task, const std::string& role, const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, "AGENT", clock);

    draw_text(fb, 1, 19, "STATE: " + state);
    draw_text(fb, 1, 30, "TASK: " + truncate_chars(task, 20));
    draw_text(fb, 1, 41, "ROLE: " + truncate_chars(role, 20));
}

void render_dynamic_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& title,
                           const std::string& line1, const std::string& line2,
                           const std::string& line3, std::optional<float> bar,
                           const std::string& clock) {
    fb.clear();
    render_header(fb, page_idx, total_pages, title, clock);

    const std::string l1 = truncate_chars(line1, 26);
    const std::string l2 = truncate_chars(line2, 26);
    const std::string l3 = truncate_chars(line3, 26);

    if (bar.has_value()) {
        const float pct = bar.value();
        if (!l1.empty()) draw_text(fb, 1, 19, l1);
        if (!l2.empty()) draw_text(fb, 1, 30, l2);
        if (!l3.empty()) {
            draw_text(fb, 1, 41, l3);
            draw_bar(fb, 100, 33, 58, pct);
        } else {
            draw_bar(fb, 2, 33, 156, pct);
        }
    } else {
        if (!l1.empty()) draw_text(fb, 1, 19, l1);
        if (!l2.empty()) draw_text(fb, 1, 30, l2);
        if (!l3.empty()) draw_text(fb, 1, 41, l3);
    }
}

void render_toast_screen(Framebuffer& fb, const std::string& message) {
    fb.clear();
    stroke_rect(fb, 2, 2, 156, 39);

    const std::vector<std::string> lines = rust_lines(message);
    const std::size_t count = std::min<std::size_t>(lines.size(), 3);
    for (std::size_t i = 0; i < count; ++i) {
        const int y = 14 + static_cast<int>(i) * 12;
        draw_text(fb, 8, y, lines[i]);
    }
}

void render_text_screen(Framebuffer& fb, const std::string& message) {
    fb.clear();

    const std::vector<std::string> lines = rust_lines(message);
    const std::size_t count = std::min<std::size_t>(lines.size(), 3);
    for (std::size_t i = 0; i < count; ++i) {
        const int y = 10 + static_cast<int>(i) * 14;
        draw_text(fb, 2, y, lines[i]);
    }
}

}  // namespace g510
