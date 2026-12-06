#include "ardia/linux/ac_linux_app_core.h"

#include "ardia/linux/ac_linux_app_call.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <unordered_map>
#include <utility>

namespace ardiacore::linux_app {

TableSelection SelectEngineApiTable(uint32_t app_abi_version,
                                    const ArdiaEngineApi* v1_table,
                                    const ArdiaEngineApi* v2_table) {
  if (app_abi_version < ARDIA_ENGINE_API_MIN_VERSION) {
    return {nullptr, "Ardia's app library ABI version " +
                         std::to_string(app_abi_version) +
                         " is older than the engine's minimum version " +
                         std::to_string(ARDIA_ENGINE_API_MIN_VERSION)};
  }
  if (app_abi_version == 1) {
    if (!v1_table) {
      return {nullptr, "Ardia's engine does not expose a v1 API table"};
    }
    return {v1_table, std::string()};
  }
  if (!v2_table) {
    return {nullptr, "Ardia's engine does not expose a v2 API table"};
  }
  return {v2_table, std::string()};
}

void AppLifecycle::BeginStart(std::thread::id ui_thread) {
  std::lock_guard<std::mutex> lock(mutex_);
  ui_thread_ = ui_thread;
  phase_ = AppPhase::kStarting;
}

void AppLifecycle::FinishStart(bool started_ok) {
  std::lock_guard<std::mutex> lock(mutex_);
  if (phase_ == AppPhase::kStarting) {
    phase_ = started_ok ? AppPhase::kRunning : AppPhase::kStopped;
  }
}

bool AppLifecycle::BeginStop() {
  std::lock_guard<std::mutex> lock(mutex_);
  if (phase_ == AppPhase::kRunning) {
    phase_ = AppPhase::kStopping;
    return true;
  }
  if (phase_ == AppPhase::kStarting) {
    phase_ = AppPhase::kStopping;
  } else if (phase_ != AppPhase::kStopping) {
    phase_ = AppPhase::kStopped;
  }
  return false;
}

void AppLifecycle::FinishStop() {
  std::lock_guard<std::mutex> lock(mutex_);
  phase_ = AppPhase::kStopped;
}

AppPhase AppLifecycle::phase() const {
  std::lock_guard<std::mutex> lock(mutex_);
  return phase_;
}

bool AppLifecycle::OnUiThread() const {
  std::lock_guard<std::mutex> lock(mutex_);
  return ui_thread_ != std::thread::id() &&
         std::this_thread::get_id() == ui_thread_;
}

bool AppLifecycle::CanDeliverCallback() const {
  std::lock_guard<std::mutex> lock(mutex_);
  return phase_ == AppPhase::kStarting || phase_ == AppPhase::kRunning;
}

bool AppLifecycle::CanDeliverReply(bool is_inline) const {
  std::lock_guard<std::mutex> lock(mutex_);
  if (phase_ == AppPhase::kStarting || phase_ == AppPhase::kRunning) {
    return true;
  }
  return phase_ == AppPhase::kStopping && is_inline && inline_call_depth_ > 0;
}

void AppLifecycle::EnterInlineCall() {
  std::lock_guard<std::mutex> lock(mutex_);
  ++inline_call_depth_;
}

void AppLifecycle::LeaveInlineCall() {
  std::lock_guard<std::mutex> lock(mutex_);
  if (inline_call_depth_ > 0) {
    --inline_call_depth_;
  }
}

int32_t AppLifecycle::TryAdmitTask(const std::function<bool()>& enqueue) {
  std::lock_guard<std::mutex> lock(mutex_);
  if (phase_ != AppPhase::kStarting && phase_ != AppPhase::kRunning) {
    return ARDIA_ENGINE_ERROR_STOPPING;
  }
  return enqueue && enqueue() ? ARDIA_ENGINE_OK : ARDIA_ENGINE_ERROR_STOPPING;
}

AppLifecycle::ScopedInlineCall::ScopedInlineCall(AppLifecycle& lifecycle)
    : lifecycle_(lifecycle) {
  lifecycle_.EnterInlineCall();
}

AppLifecycle::ScopedInlineCall::~ScopedInlineCall() {
  lifecycle_.LeaveInlineCall();
}

bool ValidFdWatchArgs(int32_t fd, uint32_t interest, ArdiaEngineFdReady ready) {
  constexpr uint32_t kKnownMask =
      ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE;
  return fd >= 0 && ready != nullptr && interest != 0 &&
         (interest & ~kKnownMask) == 0;
}

uint32_t ReadyBitsFromPollEvents(uint32_t interest,
                                 bool readable,
                                 bool writable,
                                 bool hup_or_error) {
  uint32_t ready = 0;
  if (hup_or_error || ((interest & ARDIA_ENGINE_FD_READABLE) && readable)) {
    ready |= ARDIA_ENGINE_FD_READABLE;
  }
  if ((interest & ARDIA_ENGINE_FD_WRITABLE) && (writable || hup_or_error)) {
    ready |= ARDIA_ENGINE_FD_WRITABLE;
  }
  return ready;
}

int32_t ValidateWindowSurface(const ArdiaEngineWindowSurface* surface,
                              uint32_t active_display_kind,
                              const void* expected_native_display) {
  if (!surface) {
    return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
  }
  constexpr uint32_t kMinSurfaceSize =
      static_cast<uint32_t>(offsetof(ArdiaEngineWindowSurface, nativeDisplay));
  if (surface->size < kMinSurfaceSize || surface->windowHandle == 0) {
    return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
  }
  if (surface->kind == ARDIA_ENGINE_SURFACE_NONE) {
    return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
  }
  if (surface->kind == ARDIA_ENGINE_SURFACE_X11) {
    if (active_display_kind != ARDIA_ENGINE_SURFACE_X11) {
      return ARDIA_ENGINE_ERROR_UNSUPPORTED;
    }
    if (surface->windowHandle > 0xFFFFFFFFu) {
      return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
    }
    return ARDIA_ENGINE_OK;
  }
  if (surface->kind == ARDIA_ENGINE_SURFACE_WAYLAND) {
    if (surface->size < sizeof(ArdiaEngineWindowSurface) ||
        !surface->nativeSurface || !surface->nativeShellSurface ||
        surface->windowHandle !=
            static_cast<uint64_t>(
                reinterpret_cast<uintptr_t>(surface->nativeSurface)) ||
        (expected_native_display &&
         surface->nativeDisplay != expected_native_display)) {
      return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
    }
    if (active_display_kind != ARDIA_ENGINE_SURFACE_WAYLAND ||
        !expected_native_display) {
      return ARDIA_ENGINE_ERROR_UNSUPPORTED;
    }
    return ARDIA_ENGINE_OK;
  }
  return ARDIA_ENGINE_ERROR_UNSUPPORTED;
}

bool AttachedWindows::Attach(uint64_t handle) {
  return handles_.insert(handle).second;
}

bool AttachedWindows::Detach(uint64_t handle) {
  return handles_.erase(handle) > 0;
}

bool AttachedWindows::Contains(uint64_t handle) const {
  return handles_.contains(handle);
}

std::set<uint64_t> AttachedWindows::Snapshot() const {
  return handles_;
}

void AttachedWindows::Clear() {
  handles_.clear();
}

size_t AttachedWindows::Count() const {
  return handles_.size();
}

std::optional<int> CheckedInt(double value) {
  if (!std::isfinite(value) || std::trunc(value) != value ||
      value < std::numeric_limits<int>::min() ||
      value > std::numeric_limits<int>::max()) {
    return std::nullopt;
  }
  return static_cast<int>(value);
}

std::optional<FrameRect> ScaleFrameRect(double x,
                                        double y,
                                        double width,
                                        double height,
                                        bool unit_is_px,
                                        double device_scale) {
  const double scale =
      unit_is_px || !(device_scale > 0.0) || !std::isfinite(device_scale)
          ? 1.0
          : device_scale;
  if (!std::isfinite(width) || !std::isfinite(height)) {
    return std::nullopt;
  }
  width = std::max(0.0, width);
  height = std::max(0.0, height);
  const double left = std::round(x * scale);
  const double top = std::round(y * scale);
  const double right = std::round((x + width) * scale);
  const double bottom = std::round((y + height) * scale);
  const auto px_x = CheckedInt(left);
  const auto px_y = CheckedInt(top);
  const auto px_width = CheckedInt(width > 0.0 ? std::max(right - left, 1.0) : 0.0);
  const auto px_height = CheckedInt(height > 0.0 ? std::max(bottom - top, 1.0) : 0.0);
  if (!px_x || !px_y || !px_width || !px_height || !CheckedInt(right) ||
      !CheckedInt(bottom)) {
    return std::nullopt;
  }
  const int64_t end_x = static_cast<int64_t>(*px_x) + *px_width;
  const int64_t end_y = static_cast<int64_t>(*px_y) + *px_height;
  if (end_x > std::numeric_limits<int>::max() ||
      end_y > std::numeric_limits<int>::max()) {
    return std::nullopt;
  }
  return FrameRect{*px_x, *px_y, *px_width, *px_height};
}

struct QuestionExchange::ActiveRegistry {
  std::mutex mutex;
  uintptr_t next_token = 1;
  std::unordered_map<uintptr_t, AnswerSlot*> open;
};

QuestionExchange::ActiveRegistry& QuestionExchange::Registry() {
  static ActiveRegistry& registry = *new ActiveRegistry();
  return registry;
}

void ARDIA_CALL QuestionExchange::OnAnswer(void* context, const char* json) {
  const uintptr_t token = reinterpret_cast<uintptr_t>(context);
  if (token == 0 || !json) {
    return;
  }
  ActiveRegistry& registry = Registry();
  std::lock_guard<std::mutex> lock(registry.mutex);
  auto found = registry.open.find(token);
  if (found == registry.open.end() || !found->second || found->second->answered) {
    return;
  }
  found->second->answered = true;
  found->second->json = json;
}

std::optional<std::string> QuestionExchange::Ask(
    ArdiaEngineAsk handler,
    void* context,
    std::string_view question_json) {
  if (!handler) {
    return std::nullopt;
  }
  std::string payload(question_json);
  AnswerSlot slot;
  ActiveRegistry& registry = Registry();
  uintptr_t token = 0;
  {
    std::lock_guard<std::mutex> lock(registry.mutex);
    do {
      token = registry.next_token++;
      if (token == 0) {
        token = registry.next_token++;
      }
    } while (registry.open.contains(token));
    registry.open.emplace(token, &slot);
  }
  struct ScopedClose {
    ActiveRegistry* registry;
    uintptr_t token;
    ~ScopedClose() {
      std::lock_guard<std::mutex> lock(registry->mutex);
      registry->open.erase(token);
    }
  } close_guard{&registry, token};
  CallIntoApp(handler, context, payload.c_str(), &QuestionExchange::OnAnswer,
              reinterpret_cast<void*>(token));
  {
    std::lock_guard<std::mutex> lock(registry.mutex);
    registry.open.erase(token);
  }
  if (!slot.answered) {
    return std::nullopt;
  }
  return std::move(slot.json);
}

std::string FormatDecimalUint64(uint64_t value) {
  return std::to_string(value);
}

std::optional<uint64_t> ParseDecimalUint64(std::string_view text) {
  if (text.empty() || text.size() > 20) {
    return std::nullopt;
  }
  if (text.size() > 1 && text.front() == '0') {
    return std::nullopt;
  }
  uint64_t value = 0;
  for (char c : text) {
    if (c < '0' || c > '9') {
      return std::nullopt;
    }
    const uint64_t digit = static_cast<uint64_t>(c - '0');
    if (value > (std::numeric_limits<uint64_t>::max() - digit) / 10) {
      return std::nullopt;
    }
    value = value * 10 + digit;
  }
  return value;
}

}
