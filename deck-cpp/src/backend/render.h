#pragma once

#include <cstdint>
#include <optional>
#include <string>

#include "framebuffer.h"

namespace g510 {

inline constexpr int TOTAL_BUILTIN_PAGES = 5;
inline constexpr int TOTAL_PAGES = TOTAL_BUILTIN_PAGES;

// Text is drawn with FONT_6X10 using Alphabetic baseline at (x, y), matching
// embedded-graphics MonoTextStyle + Text::new. Unsupported non-ASCII chars are
// skipped (ASCII glyph mapping only).
void draw_text(Framebuffer& fb, int x, int y, const std::string& text);

// 1px stroked rectangle (x..x+width-1, y..y+height-1); pct clamped to 0..100.
void draw_bar(Framebuffer& fb, int x, int y, int width, float pct);

void render_header(Framebuffer& fb, int page_idx, int total_pages, const std::string& title,
                   const std::string& clock);

void render_system_screen(Framebuffer& fb, int page_idx, int total_pages, float cpu_pct,
                          float mem_pct, std::optional<std::uint32_t> temp_c, float mem_total_gb,
                          const std::string& clock);

void render_network_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& iface,
                           const std::string& ip, float rx_kbs, float tx_kbs, bool vpn_active,
                           const std::string& clock);

void render_security_screen(Framebuffer& fb, int page_idx, int total_pages, std::uint32_t failed_ssh,
                            std::uint32_t vms, std::uint32_t containers, const std::string& clock);

void render_media_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& status,
                         const std::string& artist, const std::string& title, const std::string& clock);

void render_agent_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& state,
                         const std::string& task, const std::string& role, const std::string& clock);

void render_dynamic_screen(Framebuffer& fb, int page_idx, int total_pages, const std::string& title,
                           const std::string& line1, const std::string& line2,
                           const std::string& line3, std::optional<float> bar, const std::string& clock);

void render_toast_screen(Framebuffer& fb, const std::string& message);
void render_text_screen(Framebuffer& fb, const std::string& message);

}  // namespace g510
