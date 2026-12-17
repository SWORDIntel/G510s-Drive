#pragma once

#include <optional>
#include <string>

namespace g510 {

struct ServiceOptions {
    double interval = 1.0;  // Telemetry refresh interval in seconds.
    bool invert = false;    // Invert LCD pixels.
    std::optional<std::string> config_path;
};

// Port of the Rust g510d daemon main loop: IPC server, gaming-key and
// consumer-control evdev threads, LCD carousel rendering, file-based IPC
// fallbacks, and systemd watchdog notification.
int run_service(const ServiceOptions& options);

}  // namespace g510
