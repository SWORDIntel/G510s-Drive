#pragma once

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#include <nlohmann/json.hpp>

#include "alerts.h"
#include "macros.h"

namespace g510 {

struct DynamicPage {
    std::string id;
    std::string title;
    std::string line1;
    std::string line2;
    std::string line3;
    std::optional<float> bar;
};

struct PendingToast {
    std::string message;
    std::chrono::milliseconds duration{2500};
};

struct IpcState {
    mutable std::mutex pages_mutex;
    std::vector<DynamicPage> dynamic_pages;

    mutable std::mutex pending_toast_mutex;
    std::optional<PendingToast> pending_toast;

    mutable std::mutex pending_page_mutex;
    std::optional<std::size_t> pending_page;

    std::shared_ptr<MacroEngine> macro_engine;
    mutable std::mutex macro_engine_mutex;

    mutable std::mutex pending_alert_mutex;
    std::optional<RgbAlert> pending_alert;

    std::atomic<std::size_t> active_page{0};

    mutable std::mutex last_frame_mutex;
    std::optional<std::vector<std::uint8_t>> last_frame;
};

// Mirrors Rust ipc::socket_path(): G510_SOCKET (trimmed, non-empty), else
// /run/user/<uid>/g510d.sock when /run/user/<uid> exists, else /tmp/g510d.sock.
std::string socket_path();

// Handles one decoded JSON request and returns the {ok, error?, data?} object.
nlohmann::json process_request(const nlohmann::json& request, IpcState& state);

class IpcServer {
public:
    explicit IpcServer(std::shared_ptr<IpcState> state);
    ~IpcServer();
    IpcServer(const IpcServer&) = delete;
    IpcServer& operator=(const IpcServer&) = delete;

    // Binds (removing a stale socket), chmod 0600, and starts the accept thread.
    // Throws std::runtime_error on failure. The accept loop runs while
    // running->load() is true and polls with a 50 ms timeout.
    void start(const std::atomic<bool>* running);
    // Joins the accept thread and removes the socket. Safe to call twice.
    void stop();

    const std::string& path() const { return socket_path_; }

private:
    void accept_loop();
    void handle_client(int client_fd);

    std::shared_ptr<IpcState> state_;
    std::string socket_path_;
    int listen_fd_ = -1;
    const std::atomic<bool>* running_ = nullptr;
    std::thread accept_thread_;
    std::atomic<bool> thread_stop_{false};
    std::atomic<bool> joined_{false};
};

}  // namespace g510
