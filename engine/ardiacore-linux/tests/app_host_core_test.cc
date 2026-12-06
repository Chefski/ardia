#include <dlfcn.h>

#include <atomic>
#include <cassert>
#include <limits>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#include "ardia/linux/ac_linux_app_core.h"
#include "ardia/linux/ac_linux_app_launch_policy.h"
#include "ardia/linux/public/ardia_engine_api.h"

namespace {

using namespace ardiacore::linux_app;

void ARDIA_CALL DummyFdReady(void*, int32_t, uint32_t) {}

void TestAbiLayoutAndSelection() {
  static_assert(ARDIA_ENGINE_API_VERSION == 2);
  static_assert(ARDIA_ENGINE_API_MIN_VERSION == 1);
  static_assert(ARDIA_ENGINE_API_V1_SIZE == 40);
  static_assert(ARDIA_APP_ABI_VERSION == 2);
  static_assert(sizeof(ArdiaEngineApi) == 104);
  static_assert(offsetof(ArdiaEngineApi, setEventSink) == 8);
  static_assert(offsetof(ArdiaEngineApi, postTask) == 40);
  static_assert(offsetof(ArdiaEngineApi, watchFd) == 48);
  static_assert(offsetof(ArdiaEngineApi, unwatchFd) == 56);
  static_assert(offsetof(ArdiaEngineApi, display) == 64);
  static_assert(offsetof(ArdiaEngineApi, attachWindow) == 72);
  static_assert(offsetof(ArdiaEngineApi, detachWindow) == 80);
  static_assert(offsetof(ArdiaEngineApi, setQuestionHandler) == 88);
  static_assert(offsetof(ArdiaEngineApi, setDisplayDispatch) == 96);
  static_assert(sizeof(ArdiaEngineDisplay) == 24);
  static_assert(sizeof(ArdiaEngineWindowSurface) == 48);
  static_assert(offsetof(ArdiaEngineWindowSurface, nativeShellSurface) ==
                ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE);
  static_assert(offsetof(ArdiaEngineWindowSurface, nativeToplevel) == 40);

  ArdiaEngineApi v1 = {};
  v1.version = 1;
  v1.size = ARDIA_ENGINE_API_V1_SIZE;
  ArdiaEngineApi v2 = {};
  v2.version = ARDIA_ENGINE_API_VERSION;
  v2.size = sizeof(ArdiaEngineApi);

  TableSelection zero = SelectEngineApiTable(0, &v1, &v2);
  assert(zero.table == nullptr);
  assert(!zero.refusal.empty());

  TableSelection one = SelectEngineApiTable(1, &v1, &v2);
  assert(one.table == &v1);
  assert(one.refusal.empty());

  TableSelection two = SelectEngineApiTable(2, &v1, &v2);
  assert(two.table == &v2);
  assert(two.refusal.empty());

  TableSelection future = SelectEngineApiTable(5, &v1, &v2);
  assert(future.table == &v2);
  assert(future.refusal.empty());
}

void TestLifecycleAndAdmissionGate() {
  AppLifecycle lifecycle;
  assert(lifecycle.phase() == AppPhase::kIdle);
  assert(!lifecycle.CanDeliverCallback());
  assert(!lifecycle.CanDeliverReply(true));
  assert(lifecycle.TryAdmitTask([] { return true; }) == ARDIA_ENGINE_ERROR_STOPPING);

  lifecycle.BeginStart(std::this_thread::get_id());
  assert(lifecycle.phase() == AppPhase::kStarting);
  assert(lifecycle.OnUiThread());
  assert(lifecycle.CanDeliverCallback());
  assert(lifecycle.CanDeliverReply(true));
  assert(lifecycle.CanDeliverReply(false));

  bool ran = false;
  assert(lifecycle.TryAdmitTask([&] {
    ran = true;
    return true;
  }) == ARDIA_ENGINE_OK);
  assert(ran);

  lifecycle.FinishStart(true);
  assert(lifecycle.phase() == AppPhase::kRunning);

  std::atomic<int> admitted{0};
  std::atomic<int> refused{0};
  std::thread worker([&] {
    assert(!lifecycle.OnUiThread());
    for (int i = 0; i < 200; ++i) {
      int32_t rc = lifecycle.TryAdmitTask([] { return true; });
      if (rc == ARDIA_ENGINE_OK) {
        ++admitted;
      } else {
        assert(rc == ARDIA_ENGINE_ERROR_STOPPING);
        ++refused;
      }
    }
  });

  const bool should_stop = lifecycle.BeginStop();
  assert(should_stop);
  assert(lifecycle.phase() == AppPhase::kStopping);
  assert(!lifecycle.CanDeliverCallback());
  assert(!lifecycle.CanDeliverReply(false));
  assert(!lifecycle.CanDeliverReply(true));
  {
    AppLifecycle::ScopedInlineCall inline_call(lifecycle);
    assert(lifecycle.CanDeliverReply(true));
    assert(!lifecycle.CanDeliverReply(false));
  }
  assert(!lifecycle.CanDeliverReply(true));

  worker.join();
  assert(admitted.load() + refused.load() == 200);
  assert(lifecycle.TryAdmitTask([] { return true; }) == ARDIA_ENGINE_ERROR_STOPPING);

  lifecycle.FinishStop();
  assert(lifecycle.phase() == AppPhase::kStopped);
  assert(!lifecycle.BeginStop());

  AppLifecycle failed;
  failed.BeginStart(std::this_thread::get_id());
  failed.FinishStart(false);
  assert(failed.phase() == AppPhase::kStopped);
  assert(!failed.BeginStop());
  assert(!failed.CanDeliverCallback());
}

void TestFdWatchHelpers() {
  assert(!ValidFdWatchArgs(-1, ARDIA_ENGINE_FD_READABLE, &DummyFdReady));
  assert(!ValidFdWatchArgs(3, 0, &DummyFdReady));
  assert(!ValidFdWatchArgs(3, 0x4u, &DummyFdReady));
  assert(!ValidFdWatchArgs(3, ARDIA_ENGINE_FD_READABLE | 0x8u, &DummyFdReady));
  assert(!ValidFdWatchArgs(3, ARDIA_ENGINE_FD_READABLE, nullptr));
  assert(ValidFdWatchArgs(0, ARDIA_ENGINE_FD_READABLE, &DummyFdReady));
  assert(ValidFdWatchArgs(5, ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE,
                          &DummyFdReady));

  assert(ReadyBitsFromPollEvents(ARDIA_ENGINE_FD_READABLE, true, false, false) ==
         ARDIA_ENGINE_FD_READABLE);
  assert(ReadyBitsFromPollEvents(ARDIA_ENGINE_FD_READABLE, false, true, false) == 0u);
  assert(ReadyBitsFromPollEvents(ARDIA_ENGINE_FD_WRITABLE, false, true, false) ==
         ARDIA_ENGINE_FD_WRITABLE);
  assert(ReadyBitsFromPollEvents(ARDIA_ENGINE_FD_READABLE, false, false, true) ==
         ARDIA_ENGINE_FD_READABLE);
  assert(ReadyBitsFromPollEvents(ARDIA_ENGINE_FD_WRITABLE, false, false, true) ==
         (ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE));
  assert(ReadyBitsFromPollEvents(
             ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE, false, false,
             true) == (ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE));
  assert(ReadyBitsFromPollEvents(
             ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE, true, true,
             false) == (ARDIA_ENGINE_FD_READABLE | ARDIA_ENGINE_FD_WRITABLE));
}

void TestWindowSurfaceAndAttachedWindows() {
  assert(ValidateWindowSurface(nullptr, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_ERROR_BAD_ARGUMENT);

  ArdiaEngineWindowSurface surface = {};
  surface.size = sizeof(ArdiaEngineWindowSurface);
  surface.kind = ARDIA_ENGINE_SURFACE_X11;
  surface.windowHandle = 0;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_ERROR_BAD_ARGUMENT);

  surface.windowHandle = 0x100000000ull;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_ERROR_BAD_ARGUMENT);

  surface.windowHandle = 0x02400001u;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_OK);
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND, nullptr) ==
         ARDIA_ENGINE_ERROR_UNSUPPORTED);

  surface.size = 8;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_ERROR_BAD_ARGUMENT);

  surface.size = sizeof(ArdiaEngineWindowSurface);
  surface.kind = ARDIA_ENGINE_SURFACE_WIN32;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11, nullptr) ==
         ARDIA_ENGINE_ERROR_UNSUPPORTED);

  int fake_display = 1;
  int other_display = 2;
  surface.kind = ARDIA_ENGINE_SURFACE_WAYLAND;
  surface.nativeDisplay = &other_display;
  surface.nativeSurface = &fake_display;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               &fake_display) == ARDIA_ENGINE_ERROR_BAD_ARGUMENT);
  surface.nativeDisplay = &fake_display;
  surface.windowHandle = reinterpret_cast<uintptr_t>(surface.nativeSurface);
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               &fake_display) == ARDIA_ENGINE_ERROR_BAD_ARGUMENT);
  int fake_shell = 3;
  surface.nativeShellSurface = &fake_shell;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               &fake_display) == ARDIA_ENGINE_OK);
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               nullptr) == ARDIA_ENGINE_ERROR_UNSUPPORTED);
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_X11,
                               &fake_display) == ARDIA_ENGINE_ERROR_UNSUPPORTED);
  surface.windowHandle = 0x02400001u;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               &fake_display) == ARDIA_ENGINE_ERROR_BAD_ARGUMENT);
  surface.windowHandle = reinterpret_cast<uintptr_t>(surface.nativeSurface);
  surface.size = ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE;
  assert(ValidateWindowSurface(&surface, ARDIA_ENGINE_SURFACE_WAYLAND,
                               &fake_display) == ARDIA_ENGINE_ERROR_BAD_ARGUMENT);

  AttachedWindows attached;
  assert(attached.Count() == 0);
  assert(attached.Attach(0x1234));
  assert(!attached.Attach(0x1234));
  assert(attached.Contains(0x1234));
  assert(attached.Count() == 1);
  assert(attached.Detach(0x1234));
  assert(!attached.Detach(0x1234));
  assert(attached.Count() == 0);
}

void TestLaunchPolicyAndGeometry() {
  LaunchEnvironment env;
  env.is_browser_process = true;
  env.library_exists = true;
  assert(ShouldLoadAppLibrary(env));
  env.headless = true;
  assert(!ShouldLoadAppLibrary(env));
  env.headless = false;
  env.shell_switch = "webui";
  assert(!ShouldLoadAppLibrary(env));
  env.shell_switch.clear();
  env.is_browser_process = false;
  assert(!ShouldLoadAppLibrary(env));
  env.is_browser_process = true;
  env.library_exists = false;
  assert(!ShouldLoadAppLibrary(env));

  assert(DataDirSwitchValue({"ardia", "--data-dir=/tmp/eq"}, "") == "/tmp/eq");
  assert(DataDirSwitchValue({"ardia", "--data-dir", "/tmp/space"}, "") ==
         "/tmp/space");
  assert(DataDirSwitchValue({"ardia", "--data-dir=/tmp/first", "--data-dir",
                             "/tmp/second"},
                            "") == "/tmp/second");
  assert(DataDirSwitchValue({"ardia", "--", "--data-dir", "/tmp/after"}, "") ==
         "");
  assert(DataDirSwitchValue({"ardia", "--data-dir", "--", "--data-dir=/tmp/after"},
                            "") == "");
  assert(DataDirSwitchValue({"ardia", "--data-dir", "--background"}, "") == "");
  assert(DataDirSwitchValue({"ardia"}, "/tmp/fallback") == "/tmp/fallback");

  assert(ResolveAppDataDir("/tmp/cli/", "/tmp/env", "/tmp/xdg", "/home/u") ==
         std::optional<std::string>("/tmp/cli"));
  assert(ResolveAppDataDir("", "/tmp/env/", "/tmp/xdg", "/home/u") ==
         std::optional<std::string>("/tmp/env"));
  assert(ResolveAppDataDir("", "", "/tmp/xdg/", "/home/u") ==
         std::optional<std::string>("/tmp/xdg/ardia-gpui"));
  assert(ResolveAppDataDir("", "", "cache", "/home/lee") ==
         std::optional<std::string>("cache/ardia-gpui"));
  assert(ResolveAppDataDir("", "", "", "/home/u/") ==
         std::optional<std::string>("/home/u/.local/share/ardia-gpui"));
  assert(ChromiumUserDataDirFor("/tmp/scratch") == "/tmp/scratch/Chromium");

  auto dip = ScaleFrameRect(10.0, 20.0, 100.0, 50.0, false, 1.5);
  assert(dip && dip->x == 15 && dip->y == 30 && dip->width == 150 && dip->height == 75);

  auto px = ScaleFrameRect(10.0, 20.0, 100.0, 50.0, true, 2.0);
  assert(px && px->x == 10 && px->y == 20 && px->width == 100 && px->height == 50);

  auto tiny = ScaleFrameRect(0.0, 0.0, 0.1, 0.1, false, 1.0);
  assert(tiny && tiny->width == 1 && tiny->height == 1);

  const double min_int = std::numeric_limits<int>::min();
  const double max_int = std::numeric_limits<int>::max();
  const double infinity = std::numeric_limits<double>::infinity();
  const double nan = std::numeric_limits<double>::quiet_NaN();
  assert(CheckedInt(max_int) == std::numeric_limits<int>::max());
  assert(CheckedInt(min_int) == std::numeric_limits<int>::min());
  assert(CheckedInt(-2.0) == -2);
  assert(!CheckedInt(-2.5));
  assert(!CheckedInt(1.5));
  assert(!CheckedInt(1e20));
  assert(!CheckedInt(max_int + 1));
  assert(!CheckedInt(min_int - 1));
  assert(!CheckedInt(nan));
  assert(!CheckedInt(infinity));
  assert(!ScaleFrameRect(max_int, 0, 1, 1, true, 1));
  assert(!ScaleFrameRect(max_int, 0, 0.1, 1, true, 1));
  assert(!ScaleFrameRect(0, max_int, 1, 0.1, true, 1));
  assert(!ScaleFrameRect(0, min_int, 1, max_int + 1, true, 1));
  assert(!ScaleFrameRect(min_int, 0, max_int - min_int, 1, true, 1));
  assert(!ScaleFrameRect(0, max_int, 1, 1, false, 2));
  assert(!ScaleFrameRect(0, 0, infinity, 1, true, 1));
  assert(!ScaleFrameRect(nan, 0, 1, 1, true, 1));
  assert(!ScaleFrameRect(0, 0, std::numeric_limits<double>::max(), 1, false, 2));

  assert(FormatDecimalUint64(4294967297ull) == "4294967297");
  assert(ParseDecimalUint64("4294967297") == std::optional<uint64_t>(4294967297ull));
  assert(ParseDecimalUint64("0") == std::optional<uint64_t>(0ull));
  assert(!ParseDecimalUint64("01"));
  assert(!ParseDecimalUint64(""));
  assert(!ParseDecimalUint64("-1"));
}

void ARDIA_CALL AnsweringHandler(void*,
                                 const char* question,
                                 ArdiaEngineReply answer,
                                 void* ctx) {
  assert(std::string(question) == "{\"question\":\"holdsTerminate\"}");
  answer(ctx, "true");
  answer(ctx, "false");
}

void ARDIA_CALL SilentHandler(void*, const char*, ArdiaEngineReply, void*) {}

struct CapturedAnswer {
  ArdiaEngineReply answer = nullptr;
  void* ctx = nullptr;
};

void ARDIA_CALL CapturingHandler(void* state,
                                 const char*,
                                 ArdiaEngineReply answer,
                                 void* ctx) {
  auto* captured = static_cast<CapturedAnswer*>(state);
  captured->answer = answer;
  captured->ctx = ctx;
}

void TestQuestionExchange() {
  QuestionExchange exchange;
  auto answered =
      exchange.Ask(&AnsweringHandler, nullptr, "{\"question\":\"holdsTerminate\"}");
  assert(answered.has_value());
  assert(*answered == "true");
  auto silent = exchange.Ask(&SilentHandler, nullptr, "{}");
  assert(!silent.has_value());
  CapturedAnswer captured;
  auto deferred = exchange.Ask(&CapturingHandler, &captured, "{}");
  assert(!deferred.has_value());
  assert(captured.answer != nullptr);
  captured.answer(captured.ctx, "true");
  captured.answer(captured.ctx, "false");
  auto follow_up =
      exchange.Ask(&AnsweringHandler, nullptr, "{\"question\":\"holdsTerminate\"}");
  assert(follow_up.has_value());
  assert(*follow_up == "true");
  auto none = exchange.Ask(nullptr, nullptr, "{}");
  assert(!none.has_value());
}

void TestDlopenPlugin(const char* plugin_path) {
  void* handle = dlopen(plugin_path, RTLD_NOW | RTLD_LOCAL);
  assert(handle != nullptr);
  auto abi = reinterpret_cast<ArdiaAppAbiVersionFunction>(
      dlsym(handle, ARDIA_APP_ABI_VERSION_SYMBOL));
  auto start = reinterpret_cast<ArdiaAppStartFunction>(
      dlsym(handle, ARDIA_APP_START_SYMBOL));
  auto stop = reinterpret_cast<ArdiaAppStopFunction>(
      dlsym(handle, ARDIA_APP_STOP_SYMBOL));
  auto failure = reinterpret_cast<ArdiaAppStartFailureTextFunction>(
      dlsym(handle, ARDIA_APP_START_FAILURE_TEXT_SYMBOL));
  assert(abi != nullptr);
  assert(start != nullptr);
  assert(stop != nullptr);
  assert(failure != nullptr);
  assert(abi() == ARDIA_APP_ABI_VERSION);

  ArdiaEngineApi bad = {};
  bad.version = 1;
  bad.size = ARDIA_ENGINE_API_V1_SIZE;
  assert(start(&bad) != ARDIA_APP_START_OK);
  assert(std::string(failure()) == "v2 required");

  ArdiaEngineApi good = {};
  good.version = ARDIA_ENGINE_API_VERSION;
  good.size = sizeof(ArdiaEngineApi);
  assert(start(&good) == ARDIA_APP_START_OK);
  stop();
}

}

int main(int argc, char** argv) {
  TestAbiLayoutAndSelection();
  TestLifecycleAndAdmissionGate();
  TestFdWatchHelpers();
  TestWindowSurfaceAndAttachedWindows();
  TestLaunchPolicyAndGeometry();
  TestQuestionExchange();
  if (argc > 1) {
    TestDlopenPlugin(argv[1]);
  }
  std::cout << "ok\n";
  return 0;
}
