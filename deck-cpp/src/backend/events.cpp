#include "events.h"

#include <algorithm>
#include <cerrno>
#include <cstring>
#include <filesystem>
#include <linux/input.h>
#include <stdexcept>
#include <string>
#include <sys/ioctl.h>
#include <fcntl.h>
#include <unistd.h>
#include <vector>

namespace g510 {
namespace {

namespace fs = std::filesystem;

bool test_bit(const unsigned long* bits, unsigned int bit) {
    const unsigned int word = bit / (8 * sizeof(unsigned long));
    const unsigned int offset = bit % (8 * sizeof(unsigned long));
    return (bits[word] >> offset) & 1UL;
}

bool read_key_bits(int fd, unsigned long* bits, std::size_t word_count) {
    std::memset(bits, 0, word_count * sizeof(unsigned long));
    if (::ioctl(fd, EVIOCGBIT(EV_KEY, word_count * sizeof(unsigned long)), bits) < 0) {
        return false;
    }
    return true;
}

bool matches_g510_id(int fd) {
    struct input_id id {};
    if (::ioctl(fd, EVIOCGID, &id) < 0) return false;
    if (id.vendor != USB_VENDOR) return false;
    return id.product == USB_PRODUCTS[0] || id.product == USB_PRODUCTS[1];
}

std::vector<std::string> enumerate_event_nodes() {
    std::vector<std::string> paths;
    std::error_code ec;
    const fs::path dir = "/dev/input";
    if (!fs::is_directory(dir, ec)) return paths;
    for (const auto& entry : fs::directory_iterator(dir, fs::directory_options::skip_permission_denied, ec)) {
        const std::string name = entry.path().filename().string();
        if (name.rfind("event", 0) == 0) {
            paths.push_back(entry.path().string());
        }
    }
    std::sort(paths.begin(), paths.end());
    return paths;
}

template <typename Predicate>
std::optional<InputDevice> find_device(Predicate predicate) {
    const std::vector<std::string> paths = enumerate_event_nodes();
    const std::size_t word_count = (KEY_MAX / (8 * sizeof(unsigned long))) + 1;
    std::vector<unsigned long> bits(word_count);
    for (const auto& path : paths) {
        int fd = ::open(path.c_str(), O_RDWR | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0) {
            // Mirror Rust evdev RawDevice::open: fall back to read-only when the
            // node is not writable.
            fd = ::open(path.c_str(), O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        }
        if (fd < 0) continue;
        bool matched = matches_g510_id(fd);
        if (matched) {
            matched = read_key_bits(fd, bits.data(), bits.size()) && predicate(bits.data());
        }
        if (matched) {
            InputDevice device;
            device.fd = fd;
            device.path = path;
            return device;
        }
        ::close(fd);
    }
    return std::nullopt;
}

}  // namespace

std::string G510Key::name() const {
    switch (kind) {
        case Kind::G:
            return "G" + std::to_string(number);
        case Kind::Profile:
            return "M" + std::to_string(number);
        case Kind::Mr:
            return "MR";
        case Kind::LcdMenu:
            return "L" + std::to_string(number);
        case Kind::Media:
        case Kind::Other:
        default:
            return text;
    }
}

std::optional<G510Key> key_from_code(std::uint16_t code) {
    auto make_key = [](G510Key::Kind kind, int number, std::string text) {
        G510Key key;
        key.kind = kind;
        key.number = number;
        key.text = std::move(text);
        return key;
    };

    if (code >= 0x290 && code <= 0x2a1) {
        return make_key(G510Key::Kind::G, code - 0x290 + 1, "");
    }
    if (code >= 0x2b3 && code <= 0x2b5) {
        return make_key(G510Key::Kind::Profile, code - 0x2b3 + 1, "");
    }
    if (code >= 0x2a9 && code <= 0x2ab) {
        return make_key(G510Key::Kind::Profile, code - 0x2a9 + 1, "");
    }
    if (code == 0x2b0 || code == 0x2a8) {
        return make_key(G510Key::Kind::Mr, 0, "");
    }
    if (code >= 0x2b8 && code <= 0x2bc) {
        return make_key(G510Key::Kind::LcdMenu, code - 0x2b8 + 1, "");
    }

    switch (code) {
        case 113:
            return make_key(G510Key::Kind::Media, 0, "HEADPHONE_MUTE");
        case 114:
            return make_key(G510Key::Kind::Media, 0, "VOLUME_DOWN");
        case 115:
            return make_key(G510Key::Kind::Media, 0, "VOLUME_UP");
        case 164:
            return make_key(G510Key::Kind::Media, 0, "PLAY_PAUSE");
        case 166:
            return make_key(G510Key::Kind::Media, 0, "STOP");
        case 165:
            return make_key(G510Key::Kind::Media, 0, "PREVIOUS");
        case 163:
            return make_key(G510Key::Kind::Media, 0, "NEXT");
        case 190:
            return make_key(G510Key::Kind::Media, 0, "MICROPHONE_MUTE");
        default:
            return std::nullopt;
    }
}

InputDevice::~InputDevice() { close(); }

InputDevice::InputDevice(InputDevice&& other) noexcept : fd(other.fd), path(std::move(other.path)) {
    other.fd = -1;
    other.path.clear();
}

InputDevice& InputDevice::operator=(InputDevice&& other) noexcept {
    if (this != &other) {
        close();
        fd = other.fd;
        path = std::move(other.path);
        other.fd = -1;
        other.path.clear();
    }
    return *this;
}

void InputDevice::close() {
    if (fd >= 0) {
        ::close(fd);
        fd = -1;
    }
}

std::optional<InputDevice> find_gaming_device() {
    const std::size_t word_count = (KEY_MAX / (8 * sizeof(unsigned long))) + 1;
    const unsigned int macro1 = 0x290;
    const unsigned int macro18 = 0x2a1;
    if (macro1 / (8 * sizeof(unsigned long)) >= word_count) return std::nullopt;
    return find_device([macro1, macro18](const unsigned long* bits) {
        return test_bit(bits, macro1) && test_bit(bits, macro18);
    });
}

std::optional<InputDevice> find_consumer_device() {
    // Match the dedicated Consumer Control interface (KEY_VOLUMEDOWN=114,
    // KEY_VOLUMEUP=115) while explicitly rejecting the primary typing keyboard
    // interface, which also advertises volume keys and would lose all typing
    // input if grabbed with EVIOCGRAB.
    return find_device([](const unsigned long* bits) {
        return test_bit(bits, KEY_VOLUMEDOWN) && test_bit(bits, KEY_VOLUMEUP) &&
               !test_bit(bits, KEY_A) && !test_bit(bits, KEY_ENTER) &&
               !test_bit(bits, KEY_SPACE);
    });
}

void grab_device(int fd) {
    if (::ioctl(fd, EVIOCGRAB, 1) < 0) {
        throw std::runtime_error(std::string("EVIOCGRAB failed: ") + std::strerror(errno));
    }
}

std::vector<KeyEvent> read_input_events(int fd) {
    std::vector<KeyEvent> events;
    struct input_event ev {};
    bool dropping = false;
    while (true) {
        const ssize_t n = ::read(fd, &ev, sizeof(ev));
        if (n == static_cast<ssize_t>(sizeof(ev))) {
            if (ev.type == EV_SYN && ev.code == SYN_DROPPED) {
                // Kernel dropped events: discard the partial frame, skip queued
                // events until the next SYN_REPORT, and return no events.
                events.clear();
                dropping = true;
                continue;
            }
            if (dropping) {
                if (ev.type == EV_SYN && ev.code == SYN_REPORT) {
                    dropping = false;
                    return events;
                }
                continue;
            }
            KeyEvent key;
            key.type = ev.type;
            key.code = ev.code;
            key.value = ev.value;
            events.push_back(key);
            continue;
        }
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return events;
            throw std::runtime_error(std::string("input read failed: ") + std::strerror(errno));
        }
        if (n == 0) {
            throw std::runtime_error("input device closed (EOF)");
        }
        throw std::runtime_error("short read from input device");
    }
}

}  // namespace g510
