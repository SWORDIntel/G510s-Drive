#pragma once

#include <cstdint>

namespace g510 {

// ASCII FONT_6X10 from embedded-graphics 0.8.2 (96 glyphs, indices 0..95 map
// to U+0020..U+007F). Each glyph is 10 rows of 6 pixels; bit c is column c.
inline constexpr int FONT_WIDTH = 6;
inline constexpr int FONT_HEIGHT = 10;
inline constexpr int FONT_BASELINE = 7;

extern const std::uint8_t FONT_6X10_GLYPHS[96][10];

}  // namespace g510
