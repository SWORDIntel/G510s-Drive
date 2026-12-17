#pragma once

#include <cstdint>
#include <optional>
#include <string>
#include <utility>

namespace g510 {

struct CpuCounters {
    std::uint64_t total = 0;
    std::uint64_t idle = 0;

    static CpuCounters read();
    static CpuCounters read_from_path(const std::string& path);
    float percentage_since(const CpuCounters& previous) const;
};

struct MemoryInfo {
    float percentage = 0.0f;
    float used_gb = 0.0f;
    float total_gb = 0.0f;
};

MemoryInfo memory_info();
MemoryInfo memory_info_from_path(const std::string& path);
std::optional<std::uint32_t> cpu_temp_celsius();
std::pair<std::string, std::string> read_default_route();
bool check_vpn();
std::pair<std::uint64_t, std::uint64_t> read_iface_bytes(const std::string& target_iface);

struct SecurityStats {
    std::uint32_t failed_ssh_hour = 0;
    std::uint32_t vms = 0;
    std::uint32_t containers = 0;
};

SecurityStats read_security_stats();

struct MediaInfo {
    std::string status = "Stopped";
    std::string artist = "No Artist";
    std::string title = "No Media Playing";
};

MediaInfo read_mpris_media();

struct AgentStatus {
    std::string state = "IDLE";
    std::string task = "Workbench Ready";
    std::string role = "Pair Programmer";
};

AgentStatus read_agent_status();
std::string current_time_str();

}  // namespace g510
