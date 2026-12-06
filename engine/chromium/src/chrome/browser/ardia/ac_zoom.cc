// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_engine.h"

#include <cmath>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/callback_list.h"
#include "base/functional/bind.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/zoom/chrome_zoom_level_prefs.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/host_zoom_map.h"
#include "third_party/blink/public/common/page/page_zoom.h"

namespace ardia {
namespace {

content::HostZoomMap* ZoomMap(Profile* profile) {
  return content::HostZoomMap::GetDefaultForBrowserContext(profile);
}

Profile* ZoomProfile(const Call& call) {
  std::optional<int> tab = call.args().FindInt("tab");
  if (!tab) {
    return call.profile();
  }
  content::WebContents* contents = TabWithId(*tab);
  if (!contents) {
    return nullptr;
  }
  Profile* found = Profile::FromBrowserContext(contents->GetBrowserContext());
  if (call.profile()->IsOffTheRecord()) {
    return found == call.profile() ? found : nullptr;
  }
  return found->GetOriginalProfile() == call.profile() ? found : nullptr;
}

class ZoomState : public ProfileState {
 public:
  explicit ZoomState(Profile* profile) : ProfileState(profile) {
    subscription_ = ZoomMap(profile)->AddZoomLevelChangedCallback(
        base::BindRepeating(&ZoomState::Changed, base::Unretained(this)));
  }

 private:
  void Release() override { subscription_ = {}; }

  void Changed(const content::HostZoomMap::ZoomLevelChange& change) {
    if (change.mode != content::HostZoomMap::ZOOM_CHANGED_FOR_HOST) {
      return;
    }
    Emit("zoom.changed", profile(),
         base::DictValue()
             .Set("host", change.host)
             .Set("level", change.zoom_level));
  }

  base::CallbackListSubscription subscription_;
};

bool ValidZoomLevel(double level) {
  if (!std::isfinite(level)) {
    return false;
  }
  const double factor = blink::ZoomLevelToZoomFactor(level);
  return factor >= blink::kMinimumBrowserZoomFactor - 1e-6 &&
         factor <= blink::kMaximumBrowserZoomFactor + 1e-6;
}

std::optional<double> ZoomLevelArg(const base::Value* raw) {
  if (!raw) {
    return std::nullopt;
  }
  std::optional<double> level = raw->GetIfDouble();
  return level && ValidZoomLevel(*level) ? level : std::nullopt;
}

std::map<std::string, double> HostZoomLevels(content::HostZoomMap* map) {
  std::map<std::string, double> levels;
  for (const auto& entry : map->GetAllZoomLevels()) {
    if (entry.mode == content::HostZoomMap::ZOOM_CHANGED_FOR_HOST) {
      levels[entry.host] = entry.zoom_level;
    }
  }
  return levels;
}

void ForgetHostLevelsAt(content::HostZoomMap* map, double level) {
  const double current = map->GetDefaultZoomLevel();
  for (const auto& [host, kept] : HostZoomLevels(map)) {
    if (blink::ZoomValuesEqual(kept, level)) {
      map->SetZoomLevelForHost(host, current);
    }
  }
}

void RestoreHostLevels(content::HostZoomMap* map,
                       const std::map<std::string, double>& saved) {
  const std::map<std::string, double> now = HostZoomLevels(map);
  for (const auto& [host, level] : saved) {
    auto found = now.find(host);
    if (found == now.end() || !blink::ZoomValuesEqual(found->second, level)) {
      map->SetZoomLevelForHost(host, level);
    }
  }
}

}
}

AC_PROFILE_CALL(ac_zoom_list, ardia::OffTheRecord::kAllow) {
  Profile* profile = ardia::ZoomProfile(call);
  if (!profile) {
    return call.TakeReply().Error("no such tab");
  }
  ardia::StateFor<ardia::ZoomState>(profile);
  content::HostZoomMap* map = ardia::ZoomMap(profile);
  const double fallback = map->GetDefaultZoomLevel();
  base::DictValue levels;
  for (const auto& entry : map->GetAllZoomLevels()) {
    if (entry.mode == content::HostZoomMap::ZOOM_CHANGED_FOR_HOST &&
        !blink::ZoomValuesEqual(entry.zoom_level, fallback)) {
      levels.Set(entry.host, entry.zoom_level);
    }
  }
  call.TakeReply().Send(base::DictValue().Set("levels", std::move(levels)));
}

AC_PROFILE_CALL(ac_zoom_set, ardia::OffTheRecord::kAllow) {
  Profile* profile = ardia::ZoomProfile(call);
  if (!profile) {
    return call.TakeReply().Error("no such tab");
  }
  ardia::StateFor<ardia::ZoomState>(profile);
  const std::string host = call.String("host");
  if (host.empty()) {
    return call.TakeReply().Error("host required");
  }
  content::HostZoomMap* map = ardia::ZoomMap(profile);
  if (call.args().FindBool("reset").value_or(false)) {
    map->SetZoomLevelForHost(host, map->GetDefaultZoomLevel());
    return call.TakeReply().Ok();
  }
  std::optional<double> level = ardia::ZoomLevelArg(call.args().Find("level"));
  if (!level) {
    return call.TakeReply().Error("level must be a zoom level Chromium allows");
  }
  map->SetZoomLevelForHost(host, *level);
  call.TakeReply().Ok();
}

AC_PROFILE_CALL(ac_zoom_default) {
  Profile* profile = call.profile();
  ChromeZoomLevelPrefs* prefs = profile->GetZoomLevelPrefs();
  if (!prefs) {
    return call.TakeReply().Error("no zoom prefs");
  }
  const base::Value* raw = call.args().Find("level");
  if (raw) {
    std::optional<double> level = ardia::ZoomLevelArg(raw);
    if (!level) {
      return call.TakeReply().Error(
          "level must be a zoom level Chromium allows");
    }
    std::vector<std::pair<content::HostZoomMap*, std::map<std::string, double>>>
        private_levels;
    for (Profile* off_the_record : profile->GetAllOffTheRecordProfiles()) {
      content::HostZoomMap* map = ardia::ZoomMap(off_the_record);
      private_levels.emplace_back(map, ardia::HostZoomLevels(map));
    }
    ardia::ForgetHostLevelsAt(ardia::ZoomMap(profile), *level);
    prefs->SetDefaultZoomLevelPref(*level);
    for (const auto& [map, saved] : private_levels) {
      ardia::RestoreHostLevels(map, saved);
    }
  }
  call.TakeReply().Send(
      base::DictValue().Set("level", prefs->GetDefaultZoomLevelPref()));
}
