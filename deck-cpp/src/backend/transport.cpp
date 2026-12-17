#include "transport.h"

#include <dirent.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <cerrno>
#include <climits>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>
#include <utility>

namespace g510 {
namespace {

bool path_exists(const std::string& path) {
    struct stat st {};
    return ::stat(path.c_str(), &st) == 0;
}

std::string uppercase_ascii(std::string s) {
    for (char& c : s) {
        if (c >= 'a' && c <= 'z') c = static_cast<char>(c - ('a' - 'A'));
    }
    return s;
}

}  // namespace

std::optional<std::string> find_hidraw_device() {
    if (path_exists(DEFAULT_LCD_DEVICE)) {
        return std::string(DEFAULT_LCD_DEVICE);
    }

    DIR* dir = ::opendir("/sys/class/hidraw");
    if (dir != nullptr) {
        while (struct dirent* entry = ::readdir(dir)) {
            const std::string name = entry->d_name;
            if (name == "." || name == "..") continue;
            const std::string device_link = "/sys/class/hidraw/" + name + "/device";
            char resolved[PATH_MAX];
            if (::realpath(device_link.c_str(), resolved) == nullptr) continue;
            const std::string target = uppercase_ascii(std::string(resolved));
            const bool is_interface_1 =
                target.find(":1.1") != std::string::npos ||
                target.find("1.4.4:1.1") != std::string::npos;
            const bool is_g510 = target.find("046D:C22D") != std::string::npos ||
                                 target.find("046D:C22E") != std::string::npos;
            if (is_interface_1 && is_g510) {
                const std::string dev_node = "/dev/" + name;
                if (path_exists(dev_node)) {
                    ::closedir(dir);
                    return dev_node;
                }
            }
        }
        ::closedir(dir);
    }

    return std::nullopt;
}

Transport::~Transport() {
    if (fd_ >= 0) {
        ::close(fd_);
        fd_ = -1;
    }
}

Transport::Transport(Transport&& other) noexcept : fd_(other.fd_), path_(std::move(other.path_)) {
    other.fd_ = -1;
    other.path_.clear();
}

Transport& Transport::operator=(Transport&& other) noexcept {
    if (this != &other) {
        if (fd_ >= 0) ::close(fd_);
        fd_ = other.fd_;
        path_ = std::move(other.path_);
        other.fd_ = -1;
        other.path_.clear();
    }
    return *this;
}

Transport Transport::open() {
    const std::optional<std::string> path = find_hidraw_device();
    if (!path.has_value()) {
        throw std::runtime_error(
            "Logitech G510 LCD hidraw device not found (/dev/g510-lcd)");
    }
    return open_path(path.value());
}

Transport Transport::open_path(const std::string& path) {
    const int fd = ::open(path.c_str(), O_RDWR | O_NONBLOCK | O_CLOEXEC, 0);
    if (fd < 0) {
        const int err = errno;
        throw std::runtime_error(path + ": " + std::strerror(err));
    }
    Transport transport;
    transport.fd_ = fd;
    transport.path_ = path;
    return transport;
}

std::size_t Transport::write_report(const std::array<std::uint8_t, PACKET_LEN>& report) {
    if (fd_ < 0) {
        throw std::runtime_error("transport is not open");
    }
    std::size_t total = 0;
    while (total < report.size()) {
        const ssize_t n = ::write(fd_, report.data() + total, report.size() - total);
        if (n < 0) {
            if (errno == EINTR) continue;
            const int err = errno;
            throw std::runtime_error(path_ + ": " + std::strerror(err));
        }
        if (n == 0) break;
        total += static_cast<std::size_t>(n);
    }
    return total;
}

std::size_t Transport::write_framebuffer(const Framebuffer& fb, bool invert) {
    const std::array<std::uint8_t, PACKET_LEN> report = fb.pack_report(invert);
    return write_report(report);
}

}  // namespace g510
