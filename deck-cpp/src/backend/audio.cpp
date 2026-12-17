#include "audio.h"

#include <cerrno>
#include <cstring>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <string>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

extern char** environ;

namespace g510 {
namespace {

bool run_pactl(const std::vector<std::string>& args, std::string& stdout_text) {
    int pipefd[2];
    if (::pipe2(pipefd, O_CLOEXEC) != 0) return false;

    // Build argv and spawn actions before spawning; posix_spawnp avoids any
    // allocation or fd cleanup inside a forked child.
    std::vector<char*> argv;
    argv.reserve(args.size() + 1);
    for (const auto& a : args) argv.push_back(const_cast<char*>(a.c_str()));
    argv.push_back(nullptr);

    posix_spawn_file_actions_t actions;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }
    int rc = posix_spawn_file_actions_adddup2(&actions, pipefd[1], STDOUT_FILENO);
    if (rc == 0 && pipefd[1] != STDOUT_FILENO) {
        rc = posix_spawn_file_actions_addclose(&actions, pipefd[1]);
    }
    if (rc == 0) {
        rc = posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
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
    const int spawn_rc = ::posix_spawnp(&pid, "pactl", &actions, &attr, argv.data(), environ);
    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
    if (spawn_rc != 0 || pid <= 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }

    ::close(pipefd[1]);
    stdout_text.clear();
    char buf[4096];
    while (true) {
        const ssize_t n = ::read(pipefd[0], buf, sizeof(buf));
        if (n > 0) {
            stdout_text.append(buf, static_cast<std::size_t>(n));
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        break;
    }
    ::close(pipefd[0]);

    int status = 0;
    while (::waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) return false;
    }
    return WIFEXITED(status) && WEXITSTATUS(status) == 0;
}

std::optional<bool> parse_mute_output(const std::string& text) {
    if (text.find("yes") != std::string::npos) return true;
    if (text.find("true") != std::string::npos) return true;
    if (text.find("1") != std::string::npos) return true;
    return false;
}

std::optional<bool> get_mute(const char* query_arg, const char* source) {
    std::string out;
    if (run_pactl({query_arg, source}, out)) {
        return parse_mute_output(out);
    }
    return std::nullopt;
}

std::optional<bool> toggle_mute(const char* set_arg, const char* query_arg, const char* source) {
    std::string out;
    if (run_pactl({set_arg, source, "toggle"}, out)) {
        return get_mute(query_arg, source);
    }
    return std::nullopt;
}

}  // namespace

std::optional<bool> get_microphone_mute() {
    return get_mute("get-source-mute", "@DEFAULT_SOURCE@");
}

std::optional<bool> toggle_microphone_mute() {
    return toggle_mute("set-source-mute", "get-source-mute", "@DEFAULT_SOURCE@");
}

std::optional<bool> get_audio_mute() {
    return get_mute("get-sink-mute", "@DEFAULT_SINK@");
}

std::optional<bool> toggle_audio_mute() {
    return toggle_mute("set-sink-mute", "get-sink-mute", "@DEFAULT_SINK@");
}

}  // namespace g510
