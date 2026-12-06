#ifndef ARDIA_LINUX_AC_LINUX_APP_LAUNCH_POLICY_H_
#define ARDIA_LINUX_AC_LINUX_APP_LAUNCH_POLICY_H_

#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace ardiacore::linux_app {

inline constexpr std::string_view kAppLibraryFilename = "libardia_app.so";
inline constexpr std::string_view kShellSwitch = "ardia-shell";
inline constexpr std::string_view kWebUIShellValue = "webui";
inline constexpr std::string_view kDataDirSwitchName = "data-dir";
inline constexpr std::string_view kHeadlessSwitchName = "headless";
inline constexpr std::string_view kDefaultAppDataFolder = "ardia-gpui";
inline constexpr std::string_view kChromiumSubdir = "Chromium";

struct LaunchEnvironment {
  bool is_browser_process = false;
  bool headless = false;
  std::string shell_switch;
  bool library_exists = false;
};

inline bool ShouldLoadAppLibrary(const LaunchEnvironment& env) {
  return env.is_browser_process && !env.headless &&
         env.shell_switch != kWebUIShellValue && env.library_exists;
}

inline std::string TrimTrailingSlashes(std::string_view path) {
  while (path.size() > 1 && path.back() == '/') {
    path.remove_suffix(1);
  }
  return std::string(path);
}

inline std::string JoinPath(std::string_view base, std::string_view leaf) {
  if (base.empty()) {
    return std::string(leaf);
  }
  std::string result = TrimTrailingSlashes(base);
  if (result.back() != '/') {
    result.push_back('/');
  }
  result.append(leaf);
  return result;
}

inline std::string DataDirSwitchValue(const std::vector<std::string>& argv,
                                      std::string_view parsed_switch) {
  constexpr std::string_view kFlag = "--data-dir";
  constexpr std::string_view kFlagPrefix = "--data-dir=";
  std::string found;
  for (size_t i = 1; i < argv.size(); ++i) {
    const std::string_view arg(argv[i]);
    if (arg == "--") {
      break;
    }
    if (arg.starts_with(kFlagPrefix)) {
      const std::string_view value = arg.substr(kFlagPrefix.size());
      if (!value.empty()) {
        found.assign(value);
      }
      continue;
    }
    if (arg == kFlag && i + 1 < argv.size()) {
      const std::string_view next(argv[i + 1]);
      if (!next.empty() && next != "--" && !next.starts_with("--")) {
        found.assign(next);
        ++i;
      }
    }
  }
  if (!found.empty()) {
    return found;
  }
  return std::string(parsed_switch);
}

inline std::vector<std::string> LaunchArgsFromProgram(
    const std::vector<std::string>& recorded,
    std::string_view program) {
  const bool ends_in_terminator = !recorded.empty() && recorded.back().empty();
  const auto end = recorded.end() - (ends_in_terminator ? 1 : 0);
  for (auto start = recorded.begin(); start != end; ++start) {
    if (*start == program) {
      return std::vector<std::string>(start, end);
    }
  }
  return {};
}

inline std::optional<std::string> ResolveAppDataDir(
    std::string_view data_dir_switch,
    std::string_view env_data_dir,
    std::string_view xdg_data_home,
    std::string_view home) {
  if (!data_dir_switch.empty()) {
    return TrimTrailingSlashes(data_dir_switch);
  }
  if (!env_data_dir.empty()) {
    return TrimTrailingSlashes(env_data_dir);
  }
  if (!xdg_data_home.empty()) {
    return JoinPath(xdg_data_home, kDefaultAppDataFolder);
  }
  if (!home.empty()) {
    return JoinPath(JoinPath(home, ".local/share"), kDefaultAppDataFolder);
  }
  return std::nullopt;
}

inline std::string ChromiumUserDataDirFor(std::string_view app_data_dir) {
  if (app_data_dir.empty()) {
    return std::string();
  }
  return JoinPath(app_data_dir, kChromiumSubdir);
}

}

#endif
