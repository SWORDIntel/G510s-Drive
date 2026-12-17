#pragma once

#include <optional>

namespace g510 {

std::optional<bool> get_microphone_mute();
std::optional<bool> toggle_microphone_mute();
std::optional<bool> get_audio_mute();
std::optional<bool> toggle_audio_mute();

}  // namespace g510
