#include <cassert>
#include <cstdio>
#include <string_view>
#include <vector>

#include "ardia/linux/ac_linux_page_holes.h"

using namespace ardiacore::linux_app;

namespace {

bool Covers(const std::vector<PageShapeRect>& rects, int x, int y) {
  for (const PageShapeRect& rect : rects) {
    if (x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height) {
      return true;
    }
  }
  return false;
}

long Area(const std::vector<PageShapeRect>& rects) {
  long area = 0;
  for (const PageShapeRect& rect : rects) {
    area += static_cast<long>(rect.width) * rect.height;
  }
  return area;
}

void NoHolesLeavesThePageUnshaped() {
  assert(!PageShapeFor({0, 0, 800, 600}, {}, 1));
  assert(!PageShapeFor({100, 50, 800, 600}, {{0, 0, 90, 40, 0}}, 1));
  assert(!PageShapeFor({0, 0, 800, 600}, {{10, 10, 0, 40, 0}}, 1));
}

void ASquareMenuIsCutOutOfThePage() {
  const auto shape = PageShapeFor({200, 100, 800, 600}, {{300, 150, 100, 60, 0}}, 1);
  assert(shape);
  assert(!Covers(*shape, 100, 50));
  assert(!Covers(*shape, 199, 109));
  assert(Covers(*shape, 99, 50));
  assert(Covers(*shape, 200, 50));
  assert(Covers(*shape, 100, 49));
  assert(Covers(*shape, 100, 110));
  assert(Area(*shape) == 800L * 600 - 100L * 60);
  for (std::size_t i = 0; i < shape->size(); ++i) {
    for (std::size_t j = i + 1; j < shape->size(); ++j) {
      const PageShapeRect& a = (*shape)[i];
      const PageShapeRect& b = (*shape)[j];
      const bool apart = a.x + a.width <= b.x || b.x + b.width <= a.x ||
                         a.y + a.height <= b.y || b.y + b.height <= a.y;
      assert(apart);
    }
  }
}

void AnOverlayHangingOffThePageIsClipped() {
  const auto shape = PageShapeFor({0, 0, 400, 300}, {{-50, -20, 100, 60, 0}}, 1);
  assert(shape);
  assert(!Covers(*shape, 0, 0));
  assert(!Covers(*shape, 49, 39));
  assert(Covers(*shape, 50, 0));
  assert(Covers(*shape, 0, 40));
  assert(Area(*shape) == 400L * 300 - 50L * 40);
}

void ARoundedPanelKeepsThePageInItsCornersOnly() {
  const auto shape = PageShapeFor({0, 0, 400, 300}, {{100, 100, 100, 100, 12}}, 1);
  assert(shape);
  assert(Covers(*shape, 100, 100));
  assert(!Covers(*shape, 112, 100));
  assert(!Covers(*shape, 100, 112));
  assert(!Covers(*shape, 150, 150));
  assert(Covers(*shape, 199, 199));
  assert(!Covers(*shape, 187, 199));
  const long square = 400L * 300 - 100L * 100;
  assert(Area(*shape) > square);
  assert(Area(*shape) < square + 4L * 12 * 12);
}

void AScrimHidesTheWholePage() {
  const auto shape = PageShapeFor({0, 0, 800, 600}, {{0, 0, 800, 600, 0}}, 1);
  assert(shape && shape->empty());
}

void HiDpiHolesRoundOutwardInDips() {
  const auto shape = PageShapeFor({0, 0, 1600, 1200}, {{301, 201, 199, 99, 0}}, 2);
  assert(shape);
  assert(Covers(*shape, 149, 100));
  assert(!Covers(*shape, 150, 100));
  assert(!Covers(*shape, 249, 149));
  assert(Covers(*shape, 250, 149));
  assert(Covers(*shape, 150, 150));
  assert(Area(*shape) == 800L * 600 - 100L * 50);
}

void BandsMergeRowsThatMatch() {
  const auto shape = PageShapeFor({0, 0, 400, 300}, {{100, 100, 100, 100, 0}}, 1);
  assert(shape);
  assert(shape->size() == 4);
}

}

int main(int argc, char** argv) {
  const std::string_view only = argc > 1 ? argv[1] : "";
  auto run = [&](std::string_view name, void (*test)()) {
    if (only.empty() || only == name) {
      test();
    }
  };
  run("none", NoHolesLeavesThePageUnshaped);
  run("square", ASquareMenuIsCutOutOfThePage);
  run("clipped", AnOverlayHangingOffThePageIsClipped);
  run("rounded", ARoundedPanelKeepsThePageInItsCornersOnly);
  run("scrim", AScrimHidesTheWholePage);
  run("hidpi", HiDpiHolesRoundOutwardInDips);
  run("bands", BandsMergeRowsThatMatch);
  std::puts("ok");
  return 0;
}
