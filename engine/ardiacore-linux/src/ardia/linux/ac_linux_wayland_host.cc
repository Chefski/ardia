#include "ardia/linux/ac_linux_wayland_host.h"

#include <algorithm>
#include <cmath>
#include <map>
#include <string_view>

#include "base/no_destructor.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "ui/aura/window.h"
#include "ui/aura/window_tree_host.h"
#include "ui/base/base_window.h"
#include "ui/base/ozone_buildflags.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/native_ui_types.h"
#include "ui/ozone/platform_selection.h"

#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
extern void (*g_ardia_wayland_after_dispatch)();
extern void (*g_ardia_wayland_hosted_page_focused)(void* page_surface);
extern void (*g_ardia_wayland_hosted_page_gone)(void* page_surface);
extern bool (*g_ardia_wayland_hosted_key_claimed)(uint32_t time, uint32_t key);

namespace ui {
void* ArdiaWaylandDisplay();
void* ArdiaWaylandHostedSurface(gfx::AcceleratedWidget widget);
void* ArdiaWaylandHostedHostSurface(gfx::AcceleratedWidget widget);
bool ArdiaWaylandHostedAttach(gfx::AcceleratedWidget widget,
                              void* host_surface,
                              void* host_xdg_surface,
                              void* host_toplevel,
                              int offset_x_dip,
                              int offset_y_dip);
void ArdiaWaylandHostedDetach(gfx::AcceleratedWidget widget);
void ArdiaWaylandHostedDismissPopups(gfx::AcceleratedWidget widget);
void ArdiaWaylandHostedSetClip(gfx::AcceleratedWidget widget,
                               int x_dip,
                               int y_dip,
                               int width_dip,
                               int height_dip);
void ArdiaWaylandHostedSetKeyboard(gfx::AcceleratedWidget widget, bool wanted);
void ArdiaWaylandHostGone(void* host_surface);
bool ArdiaWaylandHostedHasKeyboard(gfx::AcceleratedWidget widget);
bool ArdiaWaylandHostedHasKeyboardFocus(gfx::AcceleratedWidget widget);
}
#endif

namespace ardiacore::linux_app {

namespace {

std::map<uint64_t, WaylandHostWindow>& Hosts() {
  static base::NoDestructor<std::map<uint64_t, WaylandHostWindow>> hosts;
  return *hosts;
}

ClaimedKeys& Claims() {
  static base::NoDestructor<ClaimedKeys> claims;
  return *claims;
}

aura::WindowTreeHost* TreeHostOf(BrowserWindowInterface* browser) {
  if (!browser) {
    return nullptr;
  }
  ui::BaseWindow* window = browser->GetWindow();
  gfx::NativeWindow native = window ? window->GetNativeWindow() : nullptr;
  return native ? native->GetHost() : nullptr;
}

#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
gfx::AcceleratedWidget WidgetOf(BrowserWindowInterface* browser) {
  aura::WindowTreeHost* host = TreeHostOf(browser);
  return host ? host->GetAcceleratedWidget() : gfx::kNullAcceleratedWidget;
}

bool KeyClaimedByApp(uint32_t time, uint32_t key) {
  return Claims().Take(time, key);
}
#endif

int ToDip(int value, double scale) {
  return static_cast<int>(std::lround(value / (scale > 0.0 ? scale : 1.0)));
}

int ToPixels(int value, double scale) {
  return static_cast<int>(std::lround(value * (scale > 0.0 ? scale : 1.0)));
}

bool ShowInactiveIfHidden(BrowserWindowInterface* browser) {
  ui::BaseWindow* window = browser ? browser->GetWindow() : nullptr;
  if (!window) {
    return false;
  }
  if (!window->IsVisible()) {
    window->ShowInactive();
  }
  return window->IsVisible();
}

}

bool IsRunningOnWayland() {
  const char* platform = ui::GetOzonePlatformName();
  return platform && std::string_view(platform) == "wayland";
}

void* EngineWaylandDisplay() {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  return IsRunningOnWayland() ? ui::ArdiaWaylandDisplay() : nullptr;
#else
  return nullptr;
#endif
}

std::optional<WaylandHostWindow> WaylandHostFromSurface(
    const ArdiaEngineWindowSurface* surface) {
  if (!surface || surface->kind != ARDIA_ENGINE_SURFACE_WAYLAND ||
      surface->size < sizeof(ArdiaEngineWindowSurface) ||
      !surface->nativeSurface || !surface->nativeShellSurface ||
      surface->windowHandle !=
          static_cast<uint64_t>(reinterpret_cast<uintptr_t>(surface->nativeSurface))) {
    return std::nullopt;
  }
  return WaylandHostWindow{surface->nativeSurface, surface->nativeShellSurface,
                           surface->nativeToplevel};
}

void RememberWaylandHost(uint64_t handle, const WaylandHostWindow& host) {
  Hosts()[handle] = host;
}

void ForgetWaylandHost(uint64_t handle) {
  auto found = Hosts().find(handle);
  if (found == Hosts().end()) {
    return;
  }
  const WaylandHostWindow host = found->second;
  Hosts().erase(found);
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  ui::ArdiaWaylandHostGone(host.surface);
#endif
}

std::optional<WaylandHostWindow> WaylandHostOf(uint64_t handle) {
  auto found = Hosts().find(handle);
  if (found == Hosts().end()) {
    return std::nullopt;
  }
  return found->second;
}

void* WaylandPageSurfaceOf(BrowserWindowInterface* browser) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  return widget != gfx::kNullAcceleratedWidget
             ? ui::ArdiaWaylandHostedSurface(widget)
             : nullptr;
#else
  return nullptr;
#endif
}

bool ShowWaylandPageInParent(BrowserWindowInterface* browser,
                             uint64_t parent,
                             int x,
                             int y,
                             int width,
                             int height,
                             double scale,
                             bool size_from_frame) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const std::optional<WaylandHostWindow> host = WaylandHostOf(parent);
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  aura::WindowTreeHost* tree_host = TreeHostOf(browser);
  if (!host || widget == gfx::kNullAcceleratedWidget || !tree_host) {
    return false;
  }
  if (!ui::ArdiaWaylandHostedAttach(widget, host->surface, host->shell_surface,
                                    host->toplevel, ToDip(x, scale),
                                    ToDip(y, scale))) {
    return false;
  }
  if (size_from_frame) {
    tree_host->SetBoundsInPixels(
        gfx::Rect(0, 0, std::max(1, width), std::max(1, height)));
  }
  return ShowInactiveIfHidden(browser) &&
         ui::ArdiaWaylandHostedSurface(widget) != nullptr;
#else
  return false;
#endif
}

bool PlaceWaylandPage(BrowserWindowInterface* browser,
                      uint64_t parent,
                      const gfx::Rect& frame,
                      const gfx::Rect& clip_in_frame,
                      double scale) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const std::optional<WaylandHostWindow> host = WaylandHostOf(parent);
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  aura::WindowTreeHost* tree_host = TreeHostOf(browser);
  if (!host || widget == gfx::kNullAcceleratedWidget || !tree_host ||
      ui::ArdiaWaylandHostedHostSurface(widget) != host->surface) {
    return false;
  }
  if (!ui::ArdiaWaylandHostedAttach(widget, host->surface, host->shell_surface,
                                    host->toplevel, frame.x(), frame.y())) {
    return false;
  }
  const gfx::Rect pixels(0, 0, std::max(1, ToPixels(frame.width(), scale)),
                         std::max(1, ToPixels(frame.height(), scale)));
  if (tree_host->GetBoundsInPixels() != pixels) {
    tree_host->SetBoundsInPixels(pixels);
  }
  ui::ArdiaWaylandHostedSetClip(widget, clip_in_frame.x(), clip_in_frame.y(),
                                clip_in_frame.width(), clip_in_frame.height());
  return true;
#else
  return false;
#endif
}

bool WaylandPageAttachedTo(BrowserWindowInterface* browser, uint64_t parent) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const std::optional<WaylandHostWindow> host = WaylandHostOf(parent);
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  return host && widget != gfx::kNullAcceleratedWidget &&
         ui::ArdiaWaylandHostedHostSurface(widget) == host->surface;
#else
  return false;
#endif
}

void HideWaylandPage(BrowserWindowInterface* browser, bool detach) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  if (widget == gfx::kNullAcceleratedWidget) {
    return;
  }
  SetWaylandPageKeyboard(browser, false);
  if (!detach) {
    ui::ArdiaWaylandHostedDismissPopups(widget);
    return;
  }
  ui::ArdiaWaylandHostedDetach(widget);
  if (ui::BaseWindow* window = browser->GetWindow();
      window && window->IsVisible()) {
    window->Hide();
  }
#endif
}

void SetWaylandPageKeyboard(BrowserWindowInterface* browser, bool wanted) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  if (widget != gfx::kNullAcceleratedWidget) {
    ui::ArdiaWaylandHostedSetKeyboard(widget, wanted);
  }
#endif
}

bool WaylandPageHasKeyboard(BrowserWindowInterface* browser) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  return widget != gfx::kNullAcceleratedWidget &&
         ui::ArdiaWaylandHostedHasKeyboard(widget);
#else
  return false;
#endif
}

bool WaylandPageHasKeyboardFocus(BrowserWindowInterface* browser) {
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  const gfx::AcceleratedWidget widget = WidgetOf(browser);
  return widget != gfx::kNullAcceleratedWidget &&
         ui::ArdiaWaylandHostedHasKeyboardFocus(widget);
#else
  return false;
#endif
}

void ClaimWaylandKey(uint32_t time, uint32_t key) {
  Claims().Claim(time, key);
}

void InstallWaylandHooks(const WaylandHooks& hooks) {
  Claims().Clear();
#if BUILDFLAG(SUPPORTS_OZONE_WAYLAND)
  g_ardia_wayland_after_dispatch = hooks.after_dispatch;
  g_ardia_wayland_hosted_page_focused = hooks.page_focused;
  g_ardia_wayland_hosted_page_gone = hooks.page_gone;
  g_ardia_wayland_hosted_key_claimed =
      hooks.after_dispatch ? &KeyClaimedByApp : nullptr;
#endif
}

}
