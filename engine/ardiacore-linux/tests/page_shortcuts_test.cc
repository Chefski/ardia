#include <cassert>
#include <cstdio>
#include <string_view>

#include "ardia/linux/ac_linux_page_shortcuts.h"

using namespace ardiacore::linux_app;

namespace {

PageShortcutPress Ctrl(int key_code) {
  return {.key_code = key_code, .control = true};
}

void ModifiedKeysAreOffered() {
  assert(AsksAppForPageShortcut(Ctrl('T')));
  assert(AsksAppForPageShortcut(Ctrl('L')));
  assert(AsksAppForPageShortcut(Ctrl('W')));
  assert(AsksAppForPageShortcut(Ctrl(0xBC)));
  assert(AsksAppForPageShortcut(Ctrl(0x09)));
  PageShortcutPress reopen = Ctrl('T');
  reopen.shift = true;
  assert(AsksAppForPageShortcut(reopen));
  assert(AsksAppForPageShortcut({.key_code = 0x25, .alt = true}));
  assert(AsksAppForPageShortcut({.key_code = 'K', .meta = true}));
}

void TypingStaysWithThePage() {
  assert(!AsksAppForPageShortcut({.key_code = 'T'}));
  assert(!AsksAppForPageShortcut({.key_code = 'T', .shift = true}));
  assert(!AsksAppForPageShortcut({.key_code = 0x1B}));
  assert(!AsksAppForPageShortcut({.key_code = 0x74}));
}

void ModifiersAloneAndImeKeysStayWithThePage() {
  for (int key : {0x10, 0x11, 0x12, 0x14, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xE1}) {
    assert(!AsksAppForPageShortcut(Ctrl(key)));
  }
  assert(!AsksAppForPageShortcut(Ctrl(0xE5)));
  assert(!AsksAppForPageShortcut(Ctrl(0)));
  PageShortcutPress composing = Ctrl('T');
  composing.composing = true;
  assert(!AsksAppForPageShortcut(composing));
}

void FocusedDevToolsKeepsOnlyCtrlShiftC() {
  PageShortcutPress inspect = Ctrl('C');
  inspect.shift = true;
  assert(AsksAppForPageShortcut(inspect));
  inspect.in_devtools = true;
  assert(DevToolsKeepsKey(inspect));
  assert(!AsksAppForPageShortcut(inspect));
  PageShortcutPress copy = Ctrl('C');
  copy.in_devtools = true;
  assert(!DevToolsKeepsKey(copy));
  PageShortcutPress new_tab = Ctrl('T');
  new_tab.in_devtools = true;
  assert(AsksAppForPageShortcut(new_tab));
  PageShortcutPress with_alt = inspect;
  with_alt.alt = true;
  assert(AsksAppForPageShortcut(with_alt));
}

}

int main(int argc, char** argv) {
  const std::string_view only = argc > 1 ? argv[1] : "";
  auto run = [&](std::string_view name, void (*test)()) {
    if (only.empty() || only == name) {
      test();
    }
  };
  run("modified", ModifiedKeysAreOffered);
  run("typing", TypingStaysWithThePage);
  run("modifiers", ModifiersAloneAndImeKeysStayWithThePage);
  run("devtools", FocusedDevToolsKeepsOnlyCtrlShiftC);
  std::puts("ok");
  return 0;
}
