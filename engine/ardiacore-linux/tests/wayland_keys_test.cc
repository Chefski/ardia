#include <cassert>
#include <cstdio>

#include "ardia/linux/ac_linux_wayland_keys.h"

using ardiacore::linux_app::ClaimedKeys;
using ardiacore::linux_app::KeyboardPageState;
using ardiacore::linux_app::KeyboardRequest;
using ardiacore::linux_app::PageNotice;
using ardiacore::linux_app::PageNoticeJson;
using ardiacore::linux_app::PageNotices;
using ardiacore::linux_app::PagePlacement;
using ardiacore::linux_app::PlanKeyboardRequest;
using ardiacore::linux_app::PlacementClips;
using ardiacore::linux_app::PopupAnchorOffset;
using ardiacore::linux_app::ValidPagePlacement;
using ardiacore::linux_app::WantedKeyboardPages;

void TestClaimedKeysAreTakenOnce() {
  ClaimedKeys keys;
  assert(!keys.Take(10, 28));
  keys.Claim(10, 28);
  keys.Claim(10, 29);
  assert(!keys.Take(11, 28));
  assert(keys.Take(10, 28));
  assert(!keys.Take(10, 28));
  assert(keys.Take(10, 29));
  keys.Clear();
  assert(keys.size() == 0);
}

void TestLiveClaimsAreNeverEvictedByCount() {
  ClaimedKeys keys;
  for (uint32_t key = 0; key < 200; ++key) {
    keys.Claim(5000 + key, key);
  }
  assert(keys.size() == 200);
  assert(keys.Take(5000, 0));
  assert(keys.Take(5199, 199));
}

void TestStaleClaimsExpireAcrossTheClockWrap() {
  ClaimedKeys keys;
  keys.Claim(1000, 1);
  keys.Claim(1000 + ClaimedKeys::kLiveForMs, 2);
  assert(keys.size() == 2);
  keys.Claim(1001 + ClaimedKeys::kLiveForMs, 3);
  assert(!keys.Take(1000, 1));
  assert(keys.Take(1000 + ClaimedKeys::kLiveForMs, 2));
  ClaimedKeys wrapping;
  wrapping.Claim(0xFFFFFF00u, 4);
  wrapping.Claim(0x00000100u, 5);
  assert(wrapping.Take(0xFFFFFF00u, 4));
  assert(wrapping.Take(0x00000100u, 5));
  ClaimedKeys capped;
  for (uint32_t key = 0; key < ClaimedKeys::kMostKept + 5; ++key) {
    capped.Claim(7, key);
  }
  assert(capped.size() == ClaimedKeys::kMostKept);
}

void TestTypingAfterTheChromeTakesTheKeyboardNeverReachesThePage() {
  constexpr uint32_t kF6 = 64;
  constexpr uint32_t kA = 30;
  constexpr uint32_t kS = 31;
  const std::pair<uint32_t, uint32_t> held[] = {
      {100, kF6}, {130, kA}, {160, kS}};
  ClaimedKeys claims;
  for (const auto& [time, key] : held) {
    claims.Claim(time, key);
  }
  int delivered_to_page = 0;
  for (const auto& [time, key] : held) {
    if (!claims.Take(time, key)) {
      ++delivered_to_page;
    }
  }
  assert(delivered_to_page == 0);
  assert(claims.size() == 0);
}

void TestPageNoticesKeepOrderAndDropRepeatedFocus() {
  PageNotices notices;
  notices.Push(0, false);
  assert(notices.size() == 0);
  notices.Push(7, false);
  notices.Push(7, false);
  notices.Push(7, true);
  notices.Push(9, false);
  assert(notices.size() == 3);
  std::optional<PageNotice> first = notices.Pop();
  assert(first && first->page == 7 && !first->gone);
  assert(PageNoticeJson(*first) == "{\"page\":\"7\",\"event\":\"focused\"}");
  std::optional<PageNotice> second = notices.Pop();
  assert(second && second->page == 7 && second->gone);
  assert(PageNoticeJson(*second) == "{\"page\":\"7\",\"event\":\"gone\"}");
  assert(notices.Pop()->page == 9);
  assert(!notices.Pop());
  for (uint64_t page = 1; page <= PageNotices::kKept + 5; ++page) {
    notices.Push(page, true);
  }
  assert(notices.size() == PageNotices::kKept);
  assert(notices.Pop()->page == 6);
}

void TestPlacementsClampTheClipIntoTheFrame() {
  std::optional<PagePlacement> whole =
      ValidPagePlacement({10, 20, 800, 600, 0, 0, 800, 600});
  assert(whole && !PlacementClips(*whole));
  std::optional<PagePlacement> cut =
      ValidPagePlacement({0, 0, 800, 600, 100, -5, 1000, 300});
  assert(cut && PlacementClips(*cut));
  assert(cut->clip_x == 100 && cut->clip_y == 0);
  assert(cut->clip_width == 700 && cut->clip_height == 295);
  assert(!ValidPagePlacement({0, 0, 0, 600, 0, 0, 1, 1}));
  assert(!ValidPagePlacement({0, 0, 800, 600, 0, 0, 0, 600}));
  assert(!ValidPagePlacement({0, 0, 800, 600, 900, 0, 100, 600}));
  assert(!ValidPagePlacement({0, 0, 1 << 16, 600, 0, 0, 10, 10}));
  assert(ValidPagePlacement({0, 0, 800, 600, 0, 0, 1 << 30, 1 << 30})->clip_width ==
         800);
}

void TestPopupsAnchorOnTheFullFrameOfAPageClippedAtTheLeftAndTop() {
  std::optional<PagePlacement> clipped =
      ValidPagePlacement({120, 80, 800, 600, 200, 150, 600, 450});
  assert(clipped && PlacementClips(*clipped));
  assert(PopupAnchorOffset(*clipped) == std::make_pair(120, 80));
  const int visible_x = clipped->x + clipped->clip_x;
  const int visible_y = clipped->y + clipped->clip_y;
  assert(PopupAnchorOffset(*clipped) != std::make_pair(visible_x, visible_y));
}

void TestANewPageGetsTheKeyboardItWasPromisedOnceShown() {
  WantedKeyboardPages wanted;
  const uint64_t window = 7;
  const uint64_t other_window = 8;
  const uint64_t new_page = 0x1000;
  const uint64_t split_sibling = 0x2000;
  wanted.Want(window, new_page);
  assert(wanted.Wants(window, new_page));
  assert(!wanted.Wants(window, split_sibling));
  assert(!wanted.Wants(other_window, new_page));
  wanted.Want(window, split_sibling);
  assert(!wanted.Wants(window, new_page));
  assert(wanted.Wants(window, split_sibling));
  wanted.Want(window, 0);
  assert(!wanted.Wants(window, split_sibling));
  wanted.Want(window, new_page);
  wanted.Want(other_window, split_sibling);
  wanted.ForgetPage(new_page);
  assert(!wanted.Wants(window, new_page));
  assert(wanted.Wants(other_window, split_sibling));
  wanted.ForgetWindow(other_window);
  assert(!wanted.Wants(other_window, split_sibling));
  wanted.Want(0, new_page);
  assert(!wanted.Wants(0, new_page));
}

void TestFocusMovingToAPendingPageTakesTheKeyboardFromTheShownOne() {
  WantedKeyboardPages wanted;
  const uint64_t window = 7;
  const uint64_t shown_page = 0x1000;
  const uint64_t pending_page = 0x2000;
  const uint64_t later_page = 0x3000;
  const KeyboardPageState shown{true, true, true, true};
  const KeyboardPageState created_but_not_yet_shown{true, true, false, false};
  const KeyboardPageState shown_in_another_window{true, false, true, false};
  const KeyboardPageState hidden_but_still_attached{true, true, false, true};
  wanted.Want(window, shown_page);
  assert(PlanKeyboardRequest(shown) == KeyboardRequest::kGivePageTheKeyboard);
  wanted.Want(window, pending_page);
  assert(PlanKeyboardRequest(created_but_not_yet_shown) ==
         KeyboardRequest::kReleaseOtherPagesUntilShown);
  assert(PlanKeyboardRequest(shown_in_another_window) ==
         KeyboardRequest::kReleaseOtherPagesUntilShown);
  assert(PlanKeyboardRequest(hidden_but_still_attached) ==
         KeyboardRequest::kReleaseOtherPagesUntilShown);
  assert(!wanted.Wants(window, shown_page));
  assert(wanted.Wants(window, pending_page));
  wanted.Want(window, later_page);
  assert(!wanted.Wants(window, pending_page));
  wanted.Want(window, pending_page);
  assert(wanted.Wants(window, pending_page));
  wanted.Want(window, 0);
  assert(PlanKeyboardRequest(KeyboardPageState{}) ==
         KeyboardRequest::kReleaseEveryPage);
  assert(!wanted.Wants(window, pending_page));
}

int main() {
  TestClaimedKeysAreTakenOnce();
  TestLiveClaimsAreNeverEvictedByCount();
  TestStaleClaimsExpireAcrossTheClockWrap();
  TestTypingAfterTheChromeTakesTheKeyboardNeverReachesThePage();
  TestPageNoticesKeepOrderAndDropRepeatedFocus();
  TestPlacementsClampTheClipIntoTheFrame();
  TestPopupsAnchorOnTheFullFrameOfAPageClippedAtTheLeftAndTop();
  TestANewPageGetsTheKeyboardItWasPromisedOnceShown();
  TestFocusMovingToAPendingPageTakesTheKeyboardFromTheShownOne();
  std::puts("ok");
  return 0;
}
