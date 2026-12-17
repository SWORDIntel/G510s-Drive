#include "telemetry.h"

#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <ctime>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include <nlohmann/json.hpp>

extern char** environ;

namespace g510 {
namespace {

bool read_file_text(const std::string& path, std::string& out, int& err_out) {
    err_out = 0;
    const int fd = ::open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        err_out = errno;
        return false;
    }
    out.clear();
    char buf[4096];
    for (;;) {
        const ssize_t n = ::read(fd, buf, sizeof(buf));
        if (n < 0) {
            if (errno == EINTR) continue;
            err_out = errno;
            ::close(fd);
            return false;
        }
        if (n == 0) break;
        out.append(buf, static_cast<std::size_t>(n));
    }
    ::close(fd);
    return true;
}

bool read_file_text(const std::string& path, std::string& out) {
    int err = 0;
    return read_file_text(path, out, err);
}

bool is_ascii_space(char c) {
    return std::isspace(static_cast<unsigned char>(c)) != 0;
}

std::string trim(const std::string& s) {
    std::size_t begin = 0;
    std::size_t end = s.size();
    while (begin < end && is_ascii_space(s[begin])) ++begin;
    while (end > begin && is_ascii_space(s[end - 1])) --end;
    return s.substr(begin, end - begin);
}

std::vector<std::string> split_ws(const std::string& s) {
    std::vector<std::string> out;
    std::size_t i = 0;
    while (i < s.size()) {
        while (i < s.size() && is_ascii_space(s[i])) ++i;
        if (i >= s.size()) break;
        const std::size_t start = i;
        while (i < s.size() && !is_ascii_space(s[i])) ++i;
        out.push_back(s.substr(start, i - start));
    }
    return out;
}

// Mirrors Rust str::lines().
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

// Mirrors Rust str::parse::<u64>() on an already-trimmed token.
bool parse_u64(const std::string& s, std::uint64_t& out) {
    if (s.empty()) return false;
    std::size_t i = 0;
    if (s[0] == '+') {
        i = 1;
        if (i >= s.size()) return false;
    }
    std::uint64_t value = 0;
    for (; i < s.size(); ++i) {
        const char c = s[i];
        if (c < '0' || c > '9') return false;
        const std::uint64_t digit = static_cast<std::uint64_t>(c - '0');
        if (value > (UINT64_MAX - digit) / 10) return false;
        value = value * 10 + digit;
    }
    out = value;
    return true;
}

bool parse_u32(const std::string& s, std::uint32_t& out) {
    std::uint64_t v = 0;
    if (!parse_u64(s, v)) return false;
    if (v > UINT32_MAX) return false;
    out = static_cast<std::uint32_t>(v);
    return true;
}

struct CmdOutput {
    bool success = false;
    std::string stdout_text;
};

// Runs argv[0] with posix_spawnp (no shell), capturing stdout. Returns false if the
// command could not be started.
bool run_command(const std::vector<std::string>& args, CmdOutput& out) {
    out.success = false;
    out.stdout_text.clear();
    if (args.empty()) return false;

    int pipefd[2];
    if (::pipe2(pipefd, O_CLOEXEC) != 0) return false;

    // Build argv and spawn actions before spawning; posix_spawnp avoids any
    // allocation or fd cleanup inside a forked child.
    std::vector<char*> argv;
    argv.reserve(args.size() + 1);
    for (const std::string& arg : args) {
        argv.push_back(const_cast<char*>(arg.c_str()));
    }
    argv.push_back(nullptr);

    posix_spawn_file_actions_t actions;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }
    int rc = posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDWR, 0);
    if (rc == 0) {
        rc = posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_RDWR, 0);
    }
    if (rc == 0) rc = posix_spawn_file_actions_adddup2(&actions, pipefd[1], STDOUT_FILENO);
    if (rc == 0 && pipefd[1] != STDOUT_FILENO) {
        rc = posix_spawn_file_actions_addclose(&actions, pipefd[1]);
    }
    if (rc != 0) {
        posix_spawn_file_actions_destroy(&actions);
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }
    if (pipefd[1] == STDOUT_FILENO) {
        // Same-fd dup2 does not clear FD_CLOEXEC; this only happens when stdout
        // was closed, so clear it for the one exec.
        ::fcntl(pipefd[1], F_SETFD, 0);
    }

    posix_spawnattr_t attr;
    if (posix_spawnattr_init(&attr) != 0) {
        posix_spawn_file_actions_destroy(&actions);
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }
    sigset_t empty_mask;
    sigemptyset(&empty_mask);
    sigset_t default_set;
    sigfillset(&default_set);
    posix_spawnattr_setsigmask(&attr, &empty_mask);
    posix_spawnattr_setsigdefault(&attr, &default_set);
    posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF);

    pid_t pid = -1;
    const int spawn_rc = ::posix_spawnp(&pid, argv[0], &actions, &attr, argv.data(), environ);
    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
    if (spawn_rc != 0 || pid <= 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }

    ::close(pipefd[1]);
    char buf[4096];
    for (;;) {
        const ssize_t n = ::read(pipefd[0], buf, sizeof(buf));
        if (n < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (n == 0) break;
        out.stdout_text.append(buf, static_cast<std::size_t>(n));
    }
    ::close(pipefd[0]);

    int status = 0;
    for (;;) {
        const pid_t waited = ::waitpid(pid, &status, 0);
        if (waited >= 0) break;
        if (errno != EINTR) return true;
    }
    out.success = WIFEXITED(status) && WEXITSTATUS(status) == 0;
    return true;
}

bool starts_with(const std::string& s, const char* prefix) {
    return s.rfind(prefix, 0) == 0;
}

}  // namespace

CpuCounters CpuCounters::read() {
    return read_from_path("/proc/stat");
}

CpuCounters CpuCounters::read_from_path(const std::string& path) {
    std::string content;
    int err = 0;
    if (!read_file_text(path, content, err)) {
        throw std::runtime_error("failed to read " + path + ": " + std::strerror(err));
    }
    const std::vector<std::string> lines = rust_lines(content);
    for (const std::string& line : lines) {
        const std::vector<std::string> parts = split_ws(line);
        if (parts.size() >= 5 && parts[0] == "cpu") {
            std::vector<std::uint64_t> values;
            for (std::size_t i = 1; i < parts.size(); ++i) {
                std::uint64_t v = 0;
                if (parse_u64(parts[i], v)) values.push_back(v);
            }
            std::uint64_t total = 0;
            for (std::uint64_t v : values) total += v;
            std::uint64_t idle = 0;
            if (values.size() > 3) idle += values[3];
            if (values.size() > 4) idle += values[4];
            CpuCounters counters;
            counters.total = total;
            counters.idle = idle;
            return counters;
        }
    }
    throw std::runtime_error("failed to parse /proc/stat");
}

float CpuCounters::percentage_since(const CpuCounters& previous) const {
    if (total <= previous.total) return 0.0f;
    const float total_delta = static_cast<float>(total - previous.total);
    const float idle_delta = static_cast<float>(idle - previous.idle);
    const float busy = std::max(0.0f, total_delta - idle_delta);
    const float pct = (busy / total_delta) * 100.0f;
    return std::clamp(pct, 0.0f, 100.0f);
}

MemoryInfo memory_info() {
    return memory_info_from_path("/proc/meminfo");
}

MemoryInfo memory_info_from_path(const std::string& path) {
    std::string content;
    int err = 0;
    if (!read_file_text(path, content, err)) {
        throw std::runtime_error("failed to read " + path + ": " + std::strerror(err));
    }

    std::optional<std::uint64_t> total;
    std::optional<std::uint64_t> available;

    const std::vector<std::string> lines = rust_lines(content);
    for (const std::string& line : lines) {
        const std::vector<std::string> parts = split_ws(line);
        if (parts.size() >= 2) {
            if (parts[0] == "MemTotal:") {
                std::uint64_t v = 0;
                if (parse_u64(parts[1], v)) {
                    total = v;
                } else {
                    total.reset();
                }
            } else if (parts[0] == "MemAvailable:") {
                std::uint64_t v = 0;
                if (parse_u64(parts[1], v)) {
                    available = v;
                } else {
                    available.reset();
                }
            }
        }
    }

    if (!total.has_value()) {
        throw std::runtime_error("MemTotal not found in /proc/meminfo");
    }
    const std::uint64_t tot = total.value();
    const std::uint64_t avail = available.value_or(0);

    if (tot == 0) {
        return MemoryInfo{};
    }

    const std::uint64_t used = tot > avail ? tot - avail : 0;
    const float percentage =
        std::clamp((static_cast<float>(used) / static_cast<float>(tot)) * 100.0f, 0.0f, 100.0f);
    const float total_gb = static_cast<float>(tot) / (1024.0f * 1024.0f);
    const float used_gb = static_cast<float>(used) / (1024.0f * 1024.0f);

    MemoryInfo info;
    info.percentage = percentage;
    info.used_gb = used_gb;
    info.total_gb = total_gb;
    return info;
}

std::optional<std::uint32_t> cpu_temp_celsius() {
    for (int zone = 0; zone < 8; ++zone) {
        const std::string path =
            "/sys/class/thermal/thermal_zone" + std::to_string(zone) + "/temp";
        std::string content;
        if (!read_file_text(path, content)) continue;
        std::uint32_t value = 0;
        if (!parse_u32(trim(content), value)) continue;
        return value > 1000 ? value / 1000 : value;
    }
    return std::nullopt;
}

std::pair<std::string, std::string> read_default_route() {
    CmdOutput output;
    if (run_command({"ip", "-4", "route", "get", "1.1.1.1"}, output) && output.success) {
        const std::vector<std::string> parts = split_ws(output.stdout_text);
        std::string iface = "lo";
        std::string ip = "127.0.0.1";
        for (std::size_t i = 0; i < parts.size(); ++i) {
            if (parts[i] == "dev" && i + 1 < parts.size()) {
                iface = parts[i + 1];
            } else if (parts[i] == "src" && i + 1 < parts.size()) {
                ip = parts[i + 1];
            }
        }
        return {iface, ip};
    }
    return {"vmbr0", "192.168.1.91"};
}

bool check_vpn() {
    DIR* dir = ::opendir("/sys/class/net");
    if (dir == nullptr) return false;
    bool active = false;
    while (struct dirent* entry = ::readdir(dir)) {
        const std::string name = entry->d_name;
        if (name == "." || name == "..") continue;
        if (starts_with(name, "wg") || starts_with(name, "tailscale") ||
            starts_with(name, "tun") || starts_with(name, "hc-")) {
            std::string oper;
            read_file_text("/sys/class/net/" + name + "/operstate", oper);
            const std::string trimmed = trim(oper);
            if (trimmed == "up" || trimmed == "unknown") {
                active = true;
                break;
            }
        }
    }
    ::closedir(dir);
    return active;
}

std::pair<std::uint64_t, std::uint64_t> read_iface_bytes(const std::string& target_iface) {
    std::string content;
    if (read_file_text("/proc/net/dev", content)) {
        const std::vector<std::string> lines = rust_lines(content);
        for (const std::string& line : lines) {
            const std::vector<std::string> parts = split_ws(line);
            if (parts.empty()) continue;
            std::string name = parts[0];
            while (!name.empty() && name.back() == ':') name.pop_back();
            if (name == target_iface && parts.size() >= 10) {
                std::uint64_t rx = 0;
                std::uint64_t tx = 0;
                if (!parse_u64(parts[1], rx)) rx = 0;
                if (!parse_u64(parts[9], tx)) tx = 0;
                return {rx, tx};
            }
        }
    }
    return {0, 0};
}

SecurityStats read_security_stats() {
    SecurityStats stats;
    CmdOutput output;

    if (run_command({"docker", "ps", "-q"}, output) && output.success) {
        std::uint32_t count = 0;
        for (const std::string& line : rust_lines(output.stdout_text)) {
            if (!trim(line).empty()) ++count;
        }
        stats.containers = count;
    }

    if (run_command({"pgrep", "-c", "qemu"}, output) && output.success) {
        std::uint32_t vms = 0;
        if (parse_u32(trim(output.stdout_text), vms)) {
            stats.vms = vms;
        }
    }

    if (run_command({"journalctl", "-u", "ssh", "--since", "1 hour ago", "-q"}, output) &&
        output.success) {
        std::uint32_t failed = 0;
        for (const std::string& line : rust_lines(output.stdout_text)) {
            if (line.find("Failed") != std::string::npos ||
                line.find("Invalid user") != std::string::npos) {
                ++failed;
            }
        }
        stats.failed_ssh_hour = failed;
    }

    return stats;
}

MediaInfo read_mpris_media() {
    CmdOutput output;
    if (run_command({"playerctl", "metadata", "--format", "{{status}}|{{artist}}|{{title}}"},
                    output) &&
        output.success) {
        const std::string line = trim(output.stdout_text);
        std::vector<std::string> parts;
        std::size_t start = 0;
        for (;;) {
            const std::size_t sep = line.find('|', start);
            if (sep == std::string::npos) {
                parts.push_back(line.substr(start));
                break;
            }
            parts.push_back(line.substr(start, sep - start));
            start = sep + 1;
        }
        if (parts.size() >= 3) {
            MediaInfo info;
            info.status = parts[0];
            info.artist = parts[1];
            info.title = parts[2];
            return info;
        }
    }
    MediaInfo info;
    info.status = "Stopped";
    info.artist = "No Artist";
    info.title = "No Media Playing";
    return info;
}

AgentStatus read_agent_status() {
    const std::string paths[2] = {
        "/run/user/" + std::to_string(static_cast<unsigned long>(::getuid())) + "/g510-agent.json",
        "/tmp/g510-agent.json",
    };

    for (const std::string& path : paths) {
        std::string content;
        if (!read_file_text(path, content)) continue;
        nlohmann::json value = nlohmann::json::parse(content, nullptr, false);
        if (value.is_discarded()) continue;

        auto field = [&value](const char* key, const char* fallback) -> std::string {
            if (value.is_object()) {
                const auto it = value.find(key);
                if (it != value.end() && it->is_string()) {
                    return it->get<std::string>();
                }
            }
            return fallback;
        };

        AgentStatus status;
        status.state = field("state", "ACTIVE");
        status.task = field("task", "Autonomous Agent");
        status.role = field("role", "Workbench Pair");
        return status;
    }

    AgentStatus status;
    status.state = "IDLE";
    status.task = "Workbench Ready";
    status.role = "Pair Programmer";
    return status;
}

std::string current_time_str() {
    const std::time_t now = std::time(nullptr);
    std::tm tm {};
    ::localtime_r(&now, &tm);
    char buf[16];
    std::snprintf(buf, sizeof(buf), "%02d:%02d", tm.tm_hour, tm.tm_min);
    return std::string(buf);
}

}  // namespace g510
