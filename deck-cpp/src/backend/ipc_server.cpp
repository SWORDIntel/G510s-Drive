#include "ipc_server.h"

#include <algorithm>
#include <cerrno>
#include <cctype>
#include <charconv>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <limits>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <system_error>
#include <thread>
#include <utility>
#include <vector>

#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

namespace g510 {
namespace {

std::string trim_ws(const std::string& value) {
    static constexpr const char* kWhitespace = " \t\n\r\f\v";
    const auto first = value.find_first_not_of(kWhitespace);
    if (first == std::string::npos) return std::string();
    const auto last = value.find_last_not_of(kWhitespace);
    return value.substr(first, last - first + 1);
}

std::string upper_ascii(const std::string& value) {
    std::string out = value;
    for (char& c : out) {
        c = static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
    }
    return out;
}

nlohmann::json ok_response() {
    nlohmann::json response;
    response["ok"] = true;
    return response;
}

nlohmann::json ok_response(nlohmann::json data) {
    nlohmann::json response;
    response["ok"] = true;
    response["data"] = std::move(data);
    return response;
}

nlohmann::json error_response(const std::string& message) {
    nlohmann::json response;
    response["ok"] = false;
    response["error"] = message;
    return response;
}

// Serialize an f32 the way Rust serde_json/ryu does: shortest round-trip decimal
// for the float value, instead of widening it to double first. Non-finite values
// become JSON null, matching serde_json.
nlohmann::json float_json_number(float value) {
    if (!std::isfinite(value)) return nlohmann::json(nullptr);
    char buffer[64];
    const auto result = std::to_chars(buffer, buffer + sizeof(buffer), value);
    if (result.ec != std::errc()) return nlohmann::json(nullptr);
    std::string text(buffer, result.ptr);
    if (text.find('.') == std::string::npos && text.find('e') == std::string::npos &&
        text.find('E') == std::string::npos) {
        text += ".0";
    }
    return nlohmann::json::parse(text);
}

bool json_u64(const nlohmann::json& value, std::uint64_t& out) {
    if (value.is_number_unsigned()) {
        out = value.get<std::uint64_t>();
        return true;
    }
    if (value.is_number_integer()) {
        const std::int64_t signed_value = value.get<std::int64_t>();
        if (signed_value < 0) return false;
        out = static_cast<std::uint64_t>(signed_value);
        return true;
    }
    return false;
}

const nlohmann::json* find_field(const nlohmann::json& request, const char* key) {
    if (!request.is_object()) return nullptr;
    const auto it = request.find(key);
    if (it == request.end()) return nullptr;
    return &(*it);
}

const nlohmann::json& require_field(const nlohmann::json& request, const char* key) {
    if (!request.is_object()) throw std::invalid_argument("expected a JSON object");
    const auto it = request.find(key);
    if (it == request.end()) {
        throw std::invalid_argument(std::string("missing field `") + key + "`");
    }
    return *it;
}

std::string require_string(const nlohmann::json& request, const char* key) {
    const auto& value = require_field(request, key);
    if (!value.is_string()) {
        throw std::invalid_argument(std::string("invalid type for field `") + key + "`");
    }
    return value.get<std::string>();
}

std::string string_or_default(const nlohmann::json& request, const char* key) {
    const auto* value = find_field(request, key);
    if (value == nullptr) return std::string();
    if (!value->is_string()) {
        throw std::invalid_argument(std::string("invalid type for field `") + key + "`");
    }
    return value->get<std::string>();
}

std::optional<std::string> optional_string(const nlohmann::json& request, const char* key) {
    const auto* value = find_field(request, key);
    if (value == nullptr || value->is_null()) return std::nullopt;
    if (!value->is_string()) {
        throw std::invalid_argument(std::string("invalid type for field `") + key + "`");
    }
    return value->get<std::string>();
}

bool send_all(int fd, const std::string& data) {
    std::size_t offset = 0;
    while (offset < data.size()) {
        const ssize_t sent = ::send(fd, data.data() + offset, data.size() - offset, MSG_NOSIGNAL);
        if (sent < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (sent == 0) return false;
        offset += static_cast<std::size_t>(sent);
    }
    return true;
}

void serve_client(int client_fd, const std::shared_ptr<IpcState>& state) {
    auto handle_line = [&](const std::string& raw) -> bool {
        std::string line = raw;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (trim_ws(line).empty()) return true;
        nlohmann::json response;
        try {
            const nlohmann::json request = nlohmann::json::parse(line);
            response = process_request(request, *state);
        } catch (const std::exception& e) {
            response = error_response(std::string("Invalid JSON request: ") + e.what());
        }
        std::string payload;
        try {
            payload = response.dump();
        } catch (...) {
            payload = "{\"ok\":false,\"error\":\"Serialization error\"}";
        }
        payload.push_back('\n');
        return send_all(client_fd, payload);
    };

    std::string pending;
    char buffer[4096];
    for (;;) {
        const ssize_t received = ::read(client_fd, buffer, sizeof(buffer));
        if (received < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (received == 0) {
            if (!pending.empty()) (void)handle_line(pending);
            break;
        }
        pending.append(buffer, static_cast<std::size_t>(received));
        std::size_t start = 0;
        bool stop = false;
        for (;;) {
            const std::size_t newline = pending.find('\n', start);
            if (newline == std::string::npos) break;
            const std::string line = pending.substr(start, newline - start);
            start = newline + 1;
            if (!handle_line(line)) {
                stop = true;
                break;
            }
        }
        if (stop) break;
        pending.erase(0, start);
    }
    ::close(client_fd);
}

}  // namespace

std::string socket_path() {
    if (const char* env_path = std::getenv("G510_SOCKET")) {
        const std::string trimmed = trim_ws(std::string(env_path));
        if (!trimmed.empty()) return trimmed;
    }
    const std::string run_dir = "/run/user/" + std::to_string(::getuid());
    std::error_code ec;
    if (std::filesystem::is_directory(run_dir, ec) && !ec) {
        return run_dir + "/g510d.sock";
    }
    return "/tmp/g510d.sock";
}

nlohmann::json process_request(const nlohmann::json& request, IpcState& state) {
    try {
        if (!request.is_object()) {
            return error_response("Invalid JSON request: expected a JSON object");
        }
        const auto* cmd_value = find_field(request, "cmd");
        if (cmd_value == nullptr || !cmd_value->is_string()) {
            return error_response("Invalid JSON request: missing field `cmd`");
        }
        const std::string cmd = cmd_value->get<std::string>();

        if (cmd == "ping") {
            return ok_response(nlohmann::json{{"status", "pong"}});
        }

        if (cmd == "toast") {
            std::string message = require_string(request, "message");
            std::uint64_t duration_ms = 2500;
            if (const auto* value = find_field(request, "duration_ms")) {
                if (!json_u64(*value, duration_ms)) {
                    return error_response("Invalid JSON request: invalid type for field `duration_ms`");
                }
            }
            const std::uint64_t stored = std::max<std::uint64_t>(duration_ms, 500);
            const std::uint64_t clamped =
                std::min<std::uint64_t>(stored,
                                        static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()));
            PendingToast toast;
            toast.message = std::move(message);
            toast.duration = std::chrono::milliseconds(static_cast<std::int64_t>(clamped));
            {
                std::lock_guard<std::mutex> lock(state.pending_toast_mutex);
                state.pending_toast = std::move(toast);
            }
            return ok_response();
        }

        if (cmd == "set_page") {
            const nlohmann::json* value = find_field(request, "number");
            if (value == nullptr) value = find_field(request, "page");
            if (value == nullptr) {
                return error_response("Invalid JSON request: missing field `number`");
            }
            std::uint64_t number = 0;
            if (!json_u64(*value, number)) {
                return error_response("Invalid JSON request: invalid type for field `number`");
            }
            std::lock_guard<std::mutex> lock(state.pending_page_mutex);
            state.pending_page = static_cast<std::size_t>(number);
            return ok_response();
        }

        if (cmd == "set_profile") {
            const nlohmann::json* value = find_field(request, "number");
            if (value == nullptr) value = find_field(request, "profile");
            if (value == nullptr) {
                return error_response("Invalid JSON request: missing field `number`");
            }
            std::uint64_t number = 0;
            if (!json_u64(*value, number)) {
                return error_response("Invalid JSON request: invalid type for field `number`");
            }
            if (number < 1 || number > 3) {
                return error_response("Profile number must be 1, 2, or 3");
            }
            std::lock_guard<std::mutex> lock(state.macro_engine_mutex);
            if (!state.macro_engine) {
                return error_response("Profile control unavailable");
            }
            state.macro_engine->activate_profile("M" + std::to_string(number));
            return ok_response();
        }

        if (cmd == "register_page") {
            std::string id = require_string(request, "id");
            if (trim_ws(id).empty()) {
                return error_response("Page ID cannot be empty");
            }
            std::string title = require_string(request, "title");
            std::string line1 = string_or_default(request, "line1");
            std::string line2 = string_or_default(request, "line2");
            std::string line3 = string_or_default(request, "line3");
            std::optional<float> bar;
            if (const auto* value = find_field(request, "bar"); value != nullptr && !value->is_null()) {
                if (!value->is_number()) {
                    throw std::invalid_argument("invalid type for field `bar`");
                }
                bar = static_cast<float>(value->get<double>());
            }
            const std::string title_trimmed = trim_ws(title);
            const std::string title_clean = title_trimmed.empty() ? upper_ascii(id) : title_trimmed;
            std::lock_guard<std::mutex> lock(state.pages_mutex);
            bool replaced = false;
            for (auto& page : state.dynamic_pages) {
                if (page.id == id) {
                    page.title = title_clean;
                    page.line1 = line1;
                    page.line2 = line2;
                    page.line3 = line3;
                    page.bar = bar;
                    replaced = true;
                    break;
                }
            }
            if (!replaced) {
                DynamicPage page;
                page.id = std::move(id);
                page.title = title_clean;
                page.line1 = std::move(line1);
                page.line2 = std::move(line2);
                page.line3 = std::move(line3);
                page.bar = bar;
                state.dynamic_pages.push_back(std::move(page));
            }
            return ok_response();
        }

        if (cmd == "update_page") {
            std::string id = require_string(request, "id");
            const std::optional<std::string> title = optional_string(request, "title");
            const std::optional<std::string> line1 = optional_string(request, "line1");
            const std::optional<std::string> line2 = optional_string(request, "line2");
            const std::optional<std::string> line3 = optional_string(request, "line3");
            std::optional<float> bar;
            if (const auto* value = find_field(request, "bar"); value != nullptr && !value->is_null()) {
                if (!value->is_number()) {
                    return error_response("Invalid JSON request: invalid type for field `bar`");
                }
                bar = static_cast<float>(value->get<double>());
            }
            std::lock_guard<std::mutex> lock(state.pages_mutex);
            DynamicPage* existing = nullptr;
            for (auto& page : state.dynamic_pages) {
                if (page.id == id) {
                    existing = &page;
                    break;
                }
            }
            if (existing == nullptr) {
                return error_response("No registered page with ID '" + id + "'");
            }
            if (title.has_value()) {
                const std::string trimmed = trim_ws(*title);
                if (!trimmed.empty()) existing->title = trimmed;
            }
            if (line1.has_value()) existing->line1 = *line1;
            if (line2.has_value()) existing->line2 = *line2;
            if (line3.has_value()) existing->line3 = *line3;
            if (bar.has_value()) existing->bar = bar;
            return ok_response();
        }

        if (cmd == "unregister_page") {
            std::string id = require_string(request, "id");
            std::lock_guard<std::mutex> lock(state.pages_mutex);
            const std::size_t before = state.dynamic_pages.size();
            state.dynamic_pages.erase(
                std::remove_if(state.dynamic_pages.begin(), state.dynamic_pages.end(),
                               [&id](const DynamicPage& page) { return page.id == id; }),
                state.dynamic_pages.end());
            if (state.dynamic_pages.size() < before) return ok_response();
            return error_response("No page with ID '" + id + "' found to remove");
        }

        if (cmd == "list_pages") {
            nlohmann::json pages = nlohmann::json::array();
            {
                std::lock_guard<std::mutex> lock(state.pages_mutex);
                for (const auto& page : state.dynamic_pages) {
                    nlohmann::json entry;
                    entry["id"] = page.id;
                    entry["title"] = page.title;
                    entry["line1"] = page.line1;
                    entry["line2"] = page.line2;
                    entry["line3"] = page.line3;
                    entry["bar"] =
                        page.bar.has_value() ? float_json_number(*page.bar) : nlohmann::json(nullptr);
                    pages.push_back(std::move(entry));
                }
            }
            return ok_response(std::move(pages));
        }

        if (cmd == "alert") {
            std::string mode = "flash";
            if (const auto* value = find_field(request, "mode")) {
                if (!value->is_string()) {
                    return error_response("Invalid JSON request: invalid type for field `mode`");
                }
                mode = value->get<std::string>();
            }
            std::string color = "#ff0000";
            if (const auto* value = find_field(request, "color")) {
                if (!value->is_string()) {
                    return error_response("Invalid JSON request: invalid type for field `color`");
                }
                color = value->get<std::string>();
            }
            std::uint64_t times = 3;
            if (const auto* value = find_field(request, "times")) {
                if (!json_u64(*value, times) ||
                    times > static_cast<std::uint64_t>(std::numeric_limits<std::uint32_t>::max())) {
                    return error_response("Invalid JSON request: invalid type for field `times`");
                }
            }
            double duration = 2.5;
            if (const auto* value = find_field(request, "duration")) {
                if (!value->is_number()) {
                    return error_response("Invalid JSON request: invalid type for field `duration`");
                }
                duration = value->get<double>();
            }
            RgbAlert alert;
            if (mode == "pulse") {
                alert.type = RgbAlert::Type::Pulse;
                alert.color = color;
                alert.duration = static_cast<float>(duration);
            } else {
                alert.type = RgbAlert::Type::Flash;
                alert.color = color;
                alert.times = static_cast<std::uint32_t>(times);
            }
            {
                std::lock_guard<std::mutex> lock(state.pending_alert_mutex);
                state.pending_alert = std::move(alert);
            }
            return ok_response();
        }

        if (cmd == "lcd_mirror") {
            std::optional<std::vector<std::uint8_t>> frame;
            {
                std::lock_guard<std::mutex> lock(state.last_frame_mutex);
                if (state.last_frame.has_value()) frame = *state.last_frame;
            }
            if (!frame.has_value()) {
                return error_response("No LCD frame has been written yet");
            }
            nlohmann::json bytes = nlohmann::json::array();
            for (const std::uint8_t byte : *frame) {
                bytes.push_back(static_cast<int>(byte));
            }
            nlohmann::json data;
            data["width"] = 160;
            data["height"] = 43;
            data["encoding"] = "g510_report3_bytes";
            data["data"] = std::move(bytes);
            return ok_response(std::move(data));
        }

        if (cmd == "get_status") {
            std::size_t pages_count = 0;
            {
                std::lock_guard<std::mutex> lock(state.pages_mutex);
                pages_count = state.dynamic_pages.size();
            }
            nlohmann::json data;
            data["daemon"] = "g510d";
            data["version"] = "0.2.0";
            data["active_page"] = state.active_page.load() + 1;
            data["dynamic_pages_count"] = pages_count;
            data["socket"] = socket_path();
            return ok_response(std::move(data));
        }

        return error_response("Invalid JSON request: unknown variant `" + cmd + "`");
    } catch (const std::exception& e) {
        return error_response(std::string("Invalid JSON request: ") + e.what());
    } catch (...) {
        return error_response("Invalid JSON request: unknown error");
    }
}

IpcServer::IpcServer(std::shared_ptr<IpcState> state)
    : state_(std::move(state)), socket_path_(g510::socket_path()) {}

IpcServer::~IpcServer() { stop(); }

void IpcServer::start(const std::atomic<bool>* running) {
    if (running == nullptr) {
        throw std::runtime_error("IPC running flag is required");
    }
    if (listen_fd_ >= 0 || accept_thread_.joinable()) {
        throw std::runtime_error("IPC server already started");
    }
    sockaddr_un address{};
    address.sun_family = AF_UNIX;
    if (socket_path_.size() >= sizeof(address.sun_path)) {
        throw std::runtime_error("Unix socket path too long: " + socket_path_);
    }
    std::memcpy(address.sun_path, socket_path_.c_str(), socket_path_.size() + 1);
    (void)::unlink(socket_path_.c_str());
    const int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        throw std::runtime_error(std::string("socket: ") + std::strerror(errno));
    }
    if (::bind(fd, reinterpret_cast<sockaddr*>(&address), sizeof(address)) < 0) {
        const int error = errno;
        ::close(fd);
        throw std::runtime_error(std::string("bind: ") + std::strerror(error));
    }
    (void)::chmod(socket_path_.c_str(), 0600);
    if (::listen(fd, SOMAXCONN) < 0) {
        const int error = errno;
        ::close(fd);
        (void)::unlink(socket_path_.c_str());
        throw std::runtime_error(std::string("listen: ") + std::strerror(error));
    }
    const int flags = ::fcntl(fd, F_GETFL, 0);
    if (flags >= 0) {
        (void)::fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    }
    listen_fd_ = fd;
    running_ = running;
    thread_stop_.store(false);
    joined_.store(false);
    try {
        accept_thread_ = std::thread(&IpcServer::accept_loop, this);
    } catch (...) {
        listen_fd_ = -1;
        ::close(fd);
        (void)::unlink(socket_path_.c_str());
        throw;
    }
}

void IpcServer::stop() {
    thread_stop_.store(true);
    if (accept_thread_.joinable()) {
        if (accept_thread_.get_id() == std::this_thread::get_id()) {
            accept_thread_.detach();
        } else {
            accept_thread_.join();
        }
    }
    if (listen_fd_ >= 0) {
        ::close(listen_fd_);
        listen_fd_ = -1;
    }
    if (!socket_path_.empty()) {
        (void)::unlink(socket_path_.c_str());
    }
    joined_.store(true);
}

void IpcServer::accept_loop() {
    std::cerr << "[ipc] Listening on " << socket_path_ << std::endl;
    while (!thread_stop_.load() && running_ != nullptr && running_->load()) {
        int client = ::accept4(listen_fd_, nullptr, nullptr, SOCK_CLOEXEC);
        if (client < 0 && (errno == ENOSYS || errno == EINVAL)) {
            client = ::accept(listen_fd_, nullptr, nullptr);
            if (client >= 0) {
                const int client_flags = ::fcntl(client, F_GETFD, 0);
                if (client_flags >= 0) {
                    (void)::fcntl(client, F_SETFD, client_flags | FD_CLOEXEC);
                }
            }
        }
        if (client >= 0) {
            const int flags = ::fcntl(client, F_GETFL, 0);
            if (flags >= 0) {
                (void)::fcntl(client, F_SETFL, flags & ~O_NONBLOCK);
            }
            auto state = state_;
            std::thread([client, state]() { serve_client(client, state); }).detach();
        } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
            pollfd descriptor{listen_fd_, POLLIN, 0};
            const int ready = ::poll(&descriptor, 1, 50);
            if (ready < 0) {
                if (errno != EINTR) {
                    std::cerr << "[ipc] Listener poll error: " << std::strerror(errno) << std::endl;
                    std::this_thread::sleep_for(std::chrono::milliseconds(100));
                }
            } else if (ready > 0 && (descriptor.revents & POLLIN) == 0) {
                std::cerr << "[ipc] Listener poll error: IPC listener unavailable" << std::endl;
                std::this_thread::sleep_for(std::chrono::milliseconds(100));
            }
        } else if (errno == EINTR) {
            continue;
        } else {
            std::cerr << "[ipc] Accept error: " << std::strerror(errno) << std::endl;
            std::this_thread::sleep_for(std::chrono::milliseconds(100));
        }
    }
    (void)::unlink(socket_path_.c_str());
    std::cerr << "[ipc] Stopped socket listener" << std::endl;
}

void IpcServer::handle_client(int client_fd) { serve_client(client_fd, state_); }

}  // namespace g510
