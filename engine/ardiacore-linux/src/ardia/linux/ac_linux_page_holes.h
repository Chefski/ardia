#ifndef ARDIA_LINUX_AC_LINUX_PAGE_HOLES_H_
#define ARDIA_LINUX_AC_LINUX_PAGE_HOLES_H_

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <optional>
#include <utility>
#include <vector>

namespace ardiacore::linux_app {

inline constexpr int kMaxPageShapeSide = 16384;

struct PageHoleCut {
  double x = 0;
  double y = 0;
  double width = 0;
  double height = 0;
  double radius = 0;
};

struct PageFramePx {
  double x = 0;
  double y = 0;
  double width = 0;
  double height = 0;
};

struct PageShapeRect {
  int x = 0;
  int y = 0;
  int width = 0;
  int height = 0;

  bool operator==(const PageShapeRect&) const = default;
};

namespace page_holes_detail {

struct Cut {
  int64_t left = 0;
  int64_t top = 0;
  int64_t right = 0;
  int64_t bottom = 0;
  double radius = 0;
};

using Spans = std::vector<std::pair<int, int>>;

inline bool Finite(double value) {
  return std::isfinite(value);
}

inline int64_t FloorDip(double px, double scale) {
  return static_cast<int64_t>(std::floor(px / scale));
}

inline int64_t CeilDip(double px, double scale) {
  return static_cast<int64_t>(std::ceil(px / scale));
}

inline int64_t CornerInset(const Cut& cut, int64_t row) {
  if (cut.radius <= 0) {
    return 0;
  }
  double distance = 0;
  if (row < cut.top + cut.radius) {
    distance = std::max(0.0, static_cast<double>(cut.top) + cut.radius - static_cast<double>(row + 1));
  } else if (row >= cut.bottom - cut.radius) {
    distance = std::max(0.0, static_cast<double>(row) - (static_cast<double>(cut.bottom) - cut.radius));
  } else {
    return 0;
  }
  const double reach = std::sqrt(std::max(0.0, cut.radius * cut.radius - distance * distance));
  return static_cast<int64_t>(std::floor(cut.radius - reach));
}

inline Spans KeptSpans(const std::vector<Cut>& cuts, int64_t row, int width) {
  Spans removed;
  for (const Cut& cut : cuts) {
    if (row < cut.top || row >= cut.bottom) {
      continue;
    }
    const int64_t inset = CornerInset(cut, row);
    const int64_t left = std::clamp<int64_t>(cut.left + inset, 0, width);
    const int64_t right = std::clamp<int64_t>(cut.right - inset, 0, width);
    if (right > left) {
      removed.emplace_back(static_cast<int>(left), static_cast<int>(right));
    }
  }
  std::sort(removed.begin(), removed.end());
  Spans kept;
  int at = 0;
  for (const auto& [left, right] : removed) {
    if (left > at) {
      kept.emplace_back(at, left);
    }
    at = std::max(at, right);
  }
  if (at < width) {
    kept.emplace_back(at, width);
  }
  return kept;
}

}

inline std::optional<std::vector<PageShapeRect>> PageShapeFor(
    const PageFramePx& page,
    const std::vector<PageHoleCut>& holes,
    double device_scale) {
  using namespace page_holes_detail;
  const double scale =
      Finite(device_scale) && device_scale > 0 ? device_scale : 1.0;
  if (!Finite(page.x) || !Finite(page.y) || !Finite(page.width) ||
      !Finite(page.height) || page.width <= 0 || page.height <= 0) {
    return std::nullopt;
  }
  const int width = static_cast<int>(
      std::clamp<int64_t>(CeilDip(page.width, scale), 1, kMaxPageShapeSide));
  const int height = static_cast<int>(
      std::clamp<int64_t>(CeilDip(page.height, scale), 1, kMaxPageShapeSide));
  std::vector<Cut> cuts;
  for (const PageHoleCut& hole : holes) {
    if (!Finite(hole.x) || !Finite(hole.y) || !Finite(hole.width) ||
        !Finite(hole.height) || hole.width <= 0 || hole.height <= 0) {
      continue;
    }
    const double local_x = hole.x - page.x;
    const double local_y = hole.y - page.y;
    Cut cut{
        .left = FloorDip(local_x, scale),
        .top = FloorDip(local_y, scale),
        .right = CeilDip(local_x + hole.width, scale),
        .bottom = CeilDip(local_y + hole.height, scale),
    };
    if (cut.right <= 0 || cut.bottom <= 0 || cut.left >= width ||
        cut.top >= height || cut.right <= cut.left || cut.bottom <= cut.top) {
      continue;
    }
    const double radius =
        Finite(hole.radius) && hole.radius > 0 ? hole.radius / scale : 0.0;
    const double half = static_cast<double>(
                            std::min(cut.right - cut.left, cut.bottom - cut.top)) /
                        2.0;
    cut.radius = std::min(radius, half);
    cuts.push_back(cut);
  }
  if (cuts.empty()) {
    return std::nullopt;
  }
  std::vector<PageShapeRect> rects;
  Spans band;
  int band_top = 0;
  auto flush = [&](int band_bottom) {
    for (const auto& [left, right] : band) {
      rects.push_back({left, band_top, right - left, band_bottom - band_top});
    }
  };
  for (int row = 0; row < height; ++row) {
    Spans kept = KeptSpans(cuts, row, width);
    if (row == 0) {
      band = std::move(kept);
      continue;
    }
    if (kept != band) {
      flush(row);
      band = std::move(kept);
      band_top = row;
    }
  }
  flush(height);
  return rects;
}

}

#endif
