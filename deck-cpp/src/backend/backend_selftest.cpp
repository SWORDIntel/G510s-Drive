#include <atomic>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

#include <unistd.h>

#include "ipc.h"
#include "backend/alerts.h"
#include "backend/events.h"
#include "backend/framebuffer.h"
#include "backend/ipc_server.h"
#include "backend/leds.h"
#include "backend/macros.h"
#include "backend/render.h"
#include "backend/telemetry.h"

namespace fs = std::filesystem;

namespace {

void check(bool condition, const std::string& what) {
    if (!condition) throw std::runtime_error("CHECK FAILED: " + what);
}

bool any_on(const std::array<std::uint8_t, g510::PACKET_LEN>& report) {
    for (std::size_t i = 32; i < report.size(); ++i) {
        if (report[i] != 0) return true;
    }
    return false;
}

std::string make_temp_dir(const std::string& tag) {
    std::string tmpl = (fs::temp_directory_path() / ("g510-selftest-" + tag + "-XXXXXX")).string();
    std::vector<char> buf(tmpl.begin(), tmpl.end());
    buf.push_back('\0');
    char* dir = ::mkdtemp(buf.data());
    if (!dir) throw std::runtime_error("mkdtemp failed");
    return dir;
}

void write_file(const fs::path& path, const std::string& contents) {
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    out << contents;
    if (!out) throw std::runtime_error("failed to write " + path.string());
}

std::string read_file(const fs::path& path) {
    std::ifstream in(path, std::ios::binary);
    return std::string((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
}

void test_framebuffer_and_render() {
    using namespace g510;
    Framebuffer fb;
    const auto empty = fb.pack_report(false);
    check(empty.size() == PACKET_LEN, "packet len");
    check(empty[0] == 0x03, "report id");
    for (int i = 1; i < PACKET_LEN; ++i) check(empty[i] == 0, "empty report bytes");

    fb.set_pixel(0, 0);
    fb.set_pixel(0, 7);
    fb.set_pixel(1, 8);
    auto report = fb.pack_report(false);
    check(report[32] == 0x81, "pack top-left bits");
    check(report[32 + 160 + 1] == 0x01, "pack second block");
    auto inverted = fb.pack_report(true);
    check(inverted[32] == 0x7e, "invert bits");

    Framebuffer text;
    draw_text(text, 0, 10, "A");
    check(text.get_pixel(2, 4), "draw_text FONT_6X10 baseline placement");
    check(!text.get_pixel(0, 0), "draw_text leaves outside blank");
    Framebuffer replacement;
    draw_text(replacement, 0, 10, "\xe2\x96\xbc");  // U+25BC, unsupported -> '?'
    Framebuffer question;
    draw_text(question, 0, 10, "?");
    check(replacement.pixels == question.pixels, "non-ASCII replacement glyph");

    Framebuffer screens;
    render_system_screen(screens, 0, 5, 50.0f, 75.0f, 49u, 110.2f, "12:34");
    check(any_on(screens.pack_report(false)), "system screen pixels");
    render_network_screen(screens, 1, 5, "vmbr0", "192.168.1.91", 120.0f, 45.0f, true, "12:34");
    check(any_on(screens.pack_report(false)), "network screen pixels");
    render_security_screen(screens, 2, 5, 0, 1, 3, "12:34");
    check(any_on(screens.pack_report(false)), "security screen pixels");
    render_media_screen(screens, 3, 5, "Playing", "Daft Punk", "Get Lucky", "12:34");
    check(any_on(screens.pack_report(false)), "media screen pixels");
    render_agent_screen(screens, 4, 5, "WORKING", "Carousel", "Architect", "12:34");
    check(any_on(screens.pack_report(false)), "agent screen pixels");
    render_dynamic_screen(screens, 5, 6, "WEATHER", "Temp", "Wind", "Humidity", 85.0f, "12:34");
    check(any_on(screens.pack_report(false)), "dynamic screen pixels");
    render_toast_screen(screens, "NOTIFICATION:\nTest Done!");
    check(any_on(screens.pack_report(false)), "toast screen pixels");
}

void test_telemetry() {
    g510::CpuCounters prev{100, 20};
    g510::CpuCounters cur{200, 70};
    const float pct = cur.percentage_since(prev);
    check(pct > 49.9f && pct < 50.1f, "cpu percentage delta");

    const std::string dir = make_temp_dir("telemetry");
    const fs::path meminfo = fs::path(dir) / "meminfo";
    write_file(meminfo, "MemTotal:       1048576 kB\nMemFree:         200000 kB\nMemAvailable:    419430 kB\n");
    const auto info = g510::memory_info_from_path(meminfo.string());
    check(info.percentage > 59.9f && info.percentage < 60.1f, "mem percentage");
    check(info.total_gb > 0.99f && info.total_gb < 1.01f, "mem total gb");
    check(info.used_gb > 0.59f && info.used_gb < 0.61f, "mem used gb");
    fs::remove_all(dir);

    const std::string now = g510::current_time_str();
    check(now.size() == 5 && now[2] == ':', "current time format");
    (void)g510::read_default_route();
    (void)g510::check_vpn();
}

void test_leds_and_alerts() {
    using namespace g510;
    check(parse_hex_color("#00dc00") == std::array<std::uint8_t, 3>{0, 220, 0}, "hex 1");
    check(parse_hex_color("ff0000") == std::array<std::uint8_t, 3>{255, 0, 0}, "hex 2");
    check(parse_hex_color(" #123456 ") == std::array<std::uint8_t, 3>{0x12, 0x34, 0x56}, "hex 3");
    for (const char* bad : {"red", "#123", "#12345678", "invalid"}) {
        bool threw = false;
        try {
            (void)parse_hex_color(bad);
        } catch (const std::invalid_argument&) {
            threw = true;
        }
        check(threw, std::string("bad hex rejected: ") + bad);
    }

    const std::string dir = make_temp_dir("leds");
    const fs::path live = fs::path(dir) / "g15::kbd_backlight";
    fs::create_directories(live);
    write_file(live / "brightness", "255\n");
    write_file(live / "max_brightness", "255\n");
    write_file(live / "multi_intensity", "0 220 0\n");
    const auto state = read_rgb("live", dir);
    check(state.hex == "#00dc00", "rgb read hex");
    check(state.brightness == 255, "rgb brightness");
    const auto updated = set_rgb("#ff0000", 128, "live", dir);
    check(updated.hex == "#ff0000" && updated.brightness == 128, "rgb write");
    check(read_file(live / "multi_intensity") == "255 0 0\n", "rgb attr format");

    fs::create_directories(fs::path(dir) / "g15::macro_record-1");
    check(resolve_led("g15::macro_record", dir).find("g15::macro_record-1") != std::string::npos,
          "led unique suffix");
    fs::create_directories(fs::path(dir) / "g15::macro_record-2");
    bool ambiguous = false;
    try {
        (void)resolve_led("g15::macro_record", dir);
    } catch (const std::runtime_error&) {
        ambiguous = true;
    }
    check(ambiguous, "ambiguous led rejected");
    bool missing = false;
    try {
        (void)resolve_led("nope", dir);
    } catch (const std::runtime_error&) {
        missing = true;
    }
    check(missing, "missing led rejected");
    fs::remove_all(dir);

    const auto flash = parse_alert_json(nlohmann::json::parse(R"({"type":"flash"})"));
    check(flash.type == RgbAlert::Type::Flash && flash.color == "#ff0000" && flash.times == 3,
          "alert flash defaults");
    const auto custom = parse_alert_json(
        nlohmann::json::parse(R"({"type":"flash","color":"#00ff00","times":5})"));
    check(custom.color == "#00ff00" && custom.times == 5, "alert flash values");
    const auto pulse = parse_alert_json(nlohmann::json::parse(R"({"type":"pulse"})"));
    check(pulse.type == RgbAlert::Type::Pulse && pulse.color == "#00ffff" &&
              pulse.duration == 3.0f,
          "alert pulse defaults");
    bool bad_alert = false;
    try {
        (void)parse_alert_json(nlohmann::json::parse(R"({"type":"nope"})"));
    } catch (const std::exception&) {
        bad_alert = true;
    }
    check(bad_alert, "unknown alert type rejected");
}

void test_events_and_macros() {
    using namespace g510;
    check(key_from_code(0x290)->name() == "G1", "G1");
    check(key_from_code(0x2a1)->name() == "G18", "G18");
    check(key_from_code(0x2b3)->name() == "M1", "M1");
    check(key_from_code(0x2b4)->name() == "M2", "M2");
    check(key_from_code(0x2b5)->name() == "M3", "M3");
    check(key_from_code(0x2a9)->name() == "M1", "M1 legacy");
    check(key_from_code(0x2ab)->name() == "M3", "M3 legacy");
    check(key_from_code(0x2b0)->name() == "MR", "MR");
    check(key_from_code(0x2a8)->name() == "MR", "MR legacy");
    check(key_from_code(0x2b8)->name() == "L1", "L1");
    check(key_from_code(0x2bc)->name() == "L5", "L5");
    check(key_from_code(163)->name() == "NEXT", "NEXT");
    check(key_from_code(190)->name() == "MICROPHONE_MUTE", "MICROPHONE_MUTE");
    check(key_from_code(114)->name() == "VOLUME_DOWN", "VOLUME_DOWN");
    check(!key_from_code(999).has_value(), "unknown code");

    check(parse_key_name("KEY_LEFTCTRL") == 29, "parse KEY_LEFTCTRL");
    check(parse_key_name("KEY_C") == 46, "parse KEY_C");
    check(parse_key_name("KEY_V") == 47, "parse KEY_V");
    check(parse_key_name("KEY_ENTER") == 28, "parse KEY_ENTER");
    check(parse_key_name("99") == 99, "parse numeric");
    check(!parse_key_name("UNKNOWN_KEY").has_value(), "parse unknown");

    const auto config = MacroConfig::defaults();
    check(config.version == 1, "defaults version");
    check(config.active_profile == "M1", "defaults active profile");
    check(config.profile_rgb.at("M1") == "#00dc00", "defaults M1 rgb");
    check(config.profile_rgb.at("M2") == "#dc0000", "defaults M2 rgb");
    check(config.profile_rgb.at("M3") == "#0000dc", "defaults M3 rgb");
    for (const char* prof : {"M1", "M2", "M3"}) {
        const auto& map = config.profiles.at(prof);
        for (int i = 1; i <= 18; ++i) {
            check(map.count("G" + std::to_string(i)) == 1,
                  std::string("default ") + prof + " G" + std::to_string(i));
        }
    }
    const auto& g6 = config.profiles.at("M2").at("G6");
    check(g6.type == MacroActionType::Exec && g6.argv.size() == 3 &&
              g6.argv[0] == "/usr/local/bin/g510ctl" && g6.argv[1] == "toast" &&
              g6.argv[2] == "NETWORK AUDIT\nInterfaces Verified",
          "default M2 G6 action");

    const std::string dir = make_temp_dir("macros");
    const fs::path path = fs::path(dir) / "config.json";
    save_config(config, path.string());
    const auto reloaded = load_config(path.string());
    check(reloaded.profiles.at("M1").at("G10").type == MacroActionType::Keys,
          "roundtrip keys type");
    check(reloaded.profiles.at("M1").at("G10").keys.size() == 2, "roundtrip keys size");
    check(reloaded.profile_rgb.at("M2") == "#dc0000", "roundtrip rgb");
    const auto parsed = nlohmann::json::parse(read_file(path));
    check(parsed["version"] == 1, "saved version");
    check(parsed.contains("special_actions"), "saved special_actions");
    check(parsed.contains("disable_volume_roller"), "saved disable_volume_roller");
    check(parsed.contains("volume_debounce_ms"), "saved volume_debounce_ms");

    const fs::path minimal = fs::path(dir) / "minimal.json";
    write_file(minimal, R"({
      "active_profile": "M2",
      "profiles": {
        "M2": {
          "G1": {"type": "keys", "keys": ["KEY_C"]},
          "G2": {"type": "recorded", "events": [{"code": "KEY_A", "value": 1, "delay_ms": 25}]}
        }
      }
    })");
    const auto loaded = load_config(minimal.string());
    check(loaded.active_profile == "M2", "minimal active profile");
    check(loaded.version == 1, "minimal version default");
    check(loaded.profile_rgb.at("M3") == "#0000dc", "minimal rgb default");
    check(loaded.volume_debounce_ms == 80, "minimal debounce default");
    check(!loaded.disable_volume_roller, "minimal roller default");
    check(loaded.profiles.at("M2").at("G2").type == MacroActionType::Recorded, "minimal recorded");
    check(loaded.profiles.at("M2").at("G2").events.size() == 1 &&
              loaded.profiles.at("M2").at("G2").events[0].code == "KEY_A",
          "minimal recorded event");
    bool bad_json = false;
    try {
        write_file(fs::path(dir) / "bad.json", "{");
        (void)load_config((fs::path(dir) / "bad.json").string());
    } catch (const std::exception&) {
        bad_json = true;
    }
    check(bad_json, "bad config rejected");
    fs::remove_all(dir);
}

void test_ipc_requests() {
    using namespace g510;
    auto state = std::make_shared<IpcState>();

    auto ping = process_request(nlohmann::json{{"cmd", "ping"}}, *state);
    check(ping["ok"] == true && ping["data"]["status"] == "pong", "ipc ping");

    auto status = process_request(nlohmann::json{{"cmd", "get_status"}}, *state);
    check(status["ok"] == true, "ipc status ok");
    check(status["data"]["daemon"] == "g510d", "ipc status daemon");
    check(status["data"]["version"] == "0.2.0", "ipc status version");
    check(status["data"]["active_page"] == 1, "ipc status page");
    check(status["data"]["dynamic_pages_count"] == 0, "ipc status dynamic count");

    auto toast = process_request(nlohmann::json{{"cmd", "toast"}, {"message", "hi"}}, *state);
    check(toast["ok"] == true, "ipc toast");
    {
        std::lock_guard<std::mutex> lk(state->pending_toast_mutex);
        check(state->pending_toast.has_value(), "ipc toast stored");
        check(state->pending_toast->message == "hi", "ipc toast message");
        check(state->pending_toast->duration.count() == 2500, "ipc toast default duration");
    }
    auto short_toast =
        process_request(nlohmann::json{{"cmd", "toast"}, {"message", "x"}, {"duration_ms", 10}}, *state);
    check(short_toast["ok"] == true, "ipc short toast");
    {
        std::lock_guard<std::mutex> lk(state->pending_toast_mutex);
        check(state->pending_toast->duration.count() == 500, "ipc toast min duration");
    }

    auto set_page = process_request(nlohmann::json{{"cmd", "set_page"}, {"page", 3}}, *state);
    check(set_page["ok"] == true, "ipc set_page");
    {
        std::lock_guard<std::mutex> lk(state->pending_page_mutex);
        check(state->pending_page == 3, "ipc pending page");
    }

    auto bad_profile =
        process_request(nlohmann::json{{"cmd", "set_profile"}, {"profile", 9}}, *state);
    check(bad_profile["ok"] == false, "ipc invalid profile");
    check(bad_profile["error"] == "Profile number must be 1, 2, or 3", "ipc invalid profile error");
    state->macro_engine.reset();
    auto null_profile =
        process_request(nlohmann::json{{"cmd", "set_profile"}, {"profile", 2}}, *state);
    check(null_profile["ok"] == false && null_profile["error"] == "Profile control unavailable",
          "ipc null engine profile");

    auto empty_id = process_request(nlohmann::json{{"cmd", "register_page"}, {"id", "  "}}, *state);
    check(empty_id["ok"] == false && empty_id["error"] == "Page ID cannot be empty",
          "ipc empty page id");
    auto reg = process_request(
        nlohmann::json{{"cmd", "register_page"}, {"id", "weather"}, {"title", ""},
                       {"line1", "Temp 18C"}},
        *state);
    check(reg["ok"] == true, "ipc register");
    {
        std::lock_guard<std::mutex> lk(state->pages_mutex);
        check(state->dynamic_pages.size() == 1, "ipc page stored");
        check(state->dynamic_pages[0].id == "weather", "ipc page id");
        check(state->dynamic_pages[0].title == "WEATHER", "ipc default title uppercase");
        check(state->dynamic_pages[0].line1 == "Temp 18C", "ipc page line1");
    }
    auto upd = process_request(
        nlohmann::json{{"cmd", "update_page"}, {"id", "weather"}, {"line2", "Wind 15"},
                       {"bar", 42.5}},
        *state);
    check(upd["ok"] == true, "ipc update");
    auto list = process_request(nlohmann::json{{"cmd", "list_pages"}}, *state);
    check(list["ok"] == true && list["data"].is_array() && list["data"].size() == 1,
          "ipc list pages");
    check(list["data"][0]["line2"] == "Wind 15", "ipc updated line2");
    check(list["data"][0]["bar"] == 42.5, "ipc updated bar");
    auto missing_update = process_request(
        nlohmann::json{{"cmd", "update_page"}, {"id", "nope"}, {"line1", "x"}}, *state);
    check(missing_update["ok"] == false, "ipc update missing");
    auto unreg = process_request(nlohmann::json{{"cmd", "unregister_page"}, {"id", "weather"}}, *state);
    check(unreg["ok"] == true, "ipc unregister");
    {
        std::lock_guard<std::mutex> lk(state->pages_mutex);
        check(state->dynamic_pages.empty(), "ipc page removed");
    }
    auto missing_unreg =
        process_request(nlohmann::json{{"cmd", "unregister_page"}, {"id", "weather"}}, *state);
    check(missing_unreg["ok"] == false, "ipc unregister missing");

    auto mirror_empty = process_request(nlohmann::json{{"cmd", "lcd_mirror"}}, *state);
    check(mirror_empty["ok"] == false, "ipc mirror empty");
    {
        std::lock_guard<std::mutex> lk(state->last_frame_mutex);
        state->last_frame = std::vector<std::uint8_t>(PACKET_LEN, 0x01);
    }
    auto mirror = process_request(nlohmann::json{{"cmd", "lcd_mirror"}}, *state);
    check(mirror["ok"] == true, "ipc mirror ok");
    check(mirror["data"]["width"] == 160 && mirror["data"]["height"] == 43, "ipc mirror dims");
    check(mirror["data"]["encoding"] == "g510_report3_bytes", "ipc mirror encoding");
    check(mirror["data"]["data"].size() == PACKET_LEN, "ipc mirror data len");

    auto alert = process_request(nlohmann::json{{"cmd", "alert"}, {"mode", "pulse"}}, *state);
    check(alert["ok"] == true, "ipc alert");
    {
        std::lock_guard<std::mutex> lk(state->pending_alert_mutex);
        check(state->pending_alert.has_value() && state->pending_alert->type == RgbAlert::Type::Pulse,
              "ipc alert stored");
    }
    auto unknown = process_request(nlohmann::json{{"cmd", "bogus"}}, *state);
    check(unknown["ok"] == false, "ipc unknown command");
    auto valid_ok = process_request(nlohmann::json{{"cmd", "ping"}}, *state);
    check(valid_ok.contains("data") && !valid_ok.contains("error"), "ipc success envelope");
}

void test_ipc_server() {
    const std::string dir = make_temp_dir("ipc");
    const std::string sock = (fs::path(dir) / "g510d.sock").string();
    ::setenv("G510_SOCKET", sock.c_str(), 1);

    auto state = std::make_shared<g510::IpcState>();
    std::atomic<bool> running{true};
    g510::IpcServer server(state);
    server.start(&running);
    check(fs::exists(sock), "ipc server socket created");
    {
        IpcClient client(std::chrono::milliseconds(2000));
        const auto pong = client.ping();
        check(pong["ok"] == true, "ipc server ping");
        const auto status = client.status();
        check(status["ok"] == true && status["data"]["daemon"] == "g510d", "ipc server status");
        const auto toast = client.toast("hello");
        check(toast["ok"] == true, "ipc server toast");
        check(client.request("bogus")["ok"] == false, "ipc server unknown");
    }
    running.store(false);
    server.stop();
    check(!fs::exists(sock), "ipc server socket removed");
    fs::remove_all(dir);
}

}  // namespace

int main() {
    try {
        test_framebuffer_and_render();
        test_telemetry();
        test_leds_and_alerts();
        test_events_and_macros();
        test_ipc_requests();
        test_ipc_server();
    } catch (const std::exception& e) {
        std::cerr << "backend_selftest FAILED: " << e.what() << "\n";
        return 1;
    }
    std::cout << "backend_selftest: OK\n";
    return 0;
}
