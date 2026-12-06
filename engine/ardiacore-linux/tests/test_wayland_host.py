import pathlib
import re
import unittest

from support import compile_and_run

ROOT = pathlib.Path(__file__).resolve().parents[1]
LINUX = ROOT / 'src/ardia/linux'
REPO = ROOT.parents[1]
PATCH = REPO / 'engine/patches/chromium-linux-wayland-hosted-pages.patch'


def file_sections(patch_text):
    sections = {}
    current = None
    lines = patch_text.splitlines()
    index = 0
    while index < len(lines):
        line = lines[index]
        following = lines[index + 1] if index + 1 < len(lines) else ''
        if line.startswith('--- ') and following.startswith('+++ b/') and (
                index + 2 < len(lines) and lines[index + 2].startswith('@@')):
            current = following[len('+++ b/'):]
            sections.setdefault(current, [])
            index += 2
            continue
        if current is not None:
            sections[current].append(line)
        index += 1
    return sections


def added_lines(patch_text, path):
    sections = file_sections(patch_text)
    assert path in sections, f'{path} is not in the patch'
    return '\n'.join(line[1:] for line in sections[path] if line.startswith('+'))


class WaylandHostTests(unittest.TestCase):
    def test_claimed_keys_page_notices_and_placements(self):
        output = compile_and_run(self, 'wayland-keys', [ROOT / 'tests/wayland_keys_test.cc'])
        self.assertEqual(output, 'ok\n')

    def test_the_engine_answers_every_call_the_app_makes_on_wayland(self):
        host = (LINUX / 'ac_linux_app_host.cc').read_text()
        for verb in ('keyboard.claim', 'wayland.watchPages', 'page.place', 'page.attached', 'keyboard.native'):
            self.assertIn(f'verb == "{verb}"', host, verb)

    def test_a_page_is_shown_inactive_only_after_it_is_attached_and_sized(self):
        source = (LINUX / 'ac_linux_wayland_host.cc').read_text()
        body = source[source.index('bool ShowWaylandPageInParent('):]
        body = body[:body.index('\n}\n')]
        attach = body.index('ArdiaWaylandHostedAttach(')
        bounds = body.index('SetBoundsInPixels(')
        show = body.index('ShowInactiveIfHidden(browser)')
        self.assertLess(attach, bounds)
        self.assertLess(bounds, show)
        helper = source[source.index('bool ShowInactiveIfHidden('):]
        helper = helper[:helper.index('\n}\n')]
        self.assertIn('window->ShowInactive();', helper)
        self.assertIn('return window->IsVisible();', helper)

    def test_the_shared_display_is_advertised_only_with_threaded_polling(self):
        platform = added_lines(PATCH.read_text(), 'ui/ozone/platform/wayland/ozone_platform_wayland.cc')
        calls = re.findall(r'SetArdiaWaylandConnection\((.*?)\);', platform, re.S)
        self.assertEqual(len(calls), 1, calls)
        registered = ' '.join(calls[0].split())
        self.assertEqual(registered, 'shares_display ? connection_.get() : nullptr')
        self.assertRegex(platform, r'if \(shares_display\) \{\s*use_threaded_polling = true;')

    def test_a_popup_with_no_hosted_parent_fails_instead_of_crashing(self):
        popup = added_lines(PATCH.read_text(), 'ui/ozone/platform/wayland/host/xdg_popup.cc')
        self.assertIn('return false;', popup)
        self.assertIn('host_xdg_surface()', popup)


    def test_the_shared_libwayland_links_one_exported_copy_of_its_sources(self):
        gn = added_lines(PATCH.read_text(), 'third_party/wayland/BUILD.gn')
        shared = gn[gn.index('shared_library("wayland_client_shared")'):]
        shared = shared[:shared.index('\n    }\n')]
        deps = shared[shared.index('deps = ['):]
        deps = deps[:deps.index(']')]
        for linked in (':wayland_client_protocol"', ':wayland_util"', ':wayland_private"', ':wayland_protocol_c"'):
            self.assertNotIn(linked, deps, linked)
        for source in ('src/src/wayland-util.c', 'src/src/connection.c', 'src/src/wayland-client.c'):
            self.assertIn(source, shared, source)
        self.assertIn(':wayland_client_protocol_shared_header', deps)

    def test_the_hosted_window_header_includes_only_headers_that_exist(self):
        header = added_lines(PATCH.read_text(), 'ui/ozone/platform/wayland/host/wayland_hosted_window.h')
        self.assertNotIn('ui/gfx/native_widget_types.h', header)
        self.assertIn('ui/gfx/native_ui_types.h', header)


    def test_chrome_links_one_wayland_util_through_the_shared_library(self):
        gn = added_lines(PATCH.read_text(), 'third_party/wayland/BUILD.gn')
        group = gn[gn.index('group("wayland_util")'):]
        group = group[:group.index('\n  }\n')]
        self.assertIn('current_toolchain == default_toolchain', group)
        self.assertIn('":wayland_client_shared"', group)
        self.assertIn('":wayland_util_static"', group)
        self.assertIn(':wayland_util_static', gn[gn.index('deps = [ "//third_party/expat" ]'):])

    def test_page_popups_anchor_on_the_placed_frame_not_its_visible_part(self):
        source = (LINUX / 'ac_linux_wayland_host.cc').read_text()
        place = source[source.index('bool PlaceWaylandPage('):]
        place = place[:place.index('\n}\n')]
        self.assertIn('host->toplevel, frame.x(), frame.y())', place)
        self.assertIn('ui::ArdiaWaylandHostedHostSurface(widget) != host->surface', place)
        host = (LINUX / 'ac_linux_app_host.cc').read_text()
        apply = host[host.index('bool ApplyPlacement('):]
        apply = apply[:apply.index('\n  }\n')]
        self.assertIn('PopupAnchorOffset(placement)', apply)
        show = host[host.index('base::DictValue ShowTab('):]
        show = show[:show.index('\n  }\n')]
        self.assertLess(show.index('PlacePage('), show.index('ApplyPlacement(browser, hosted, parent)'))

    def test_a_deleted_line_that_looks_like_a_file_header_keeps_later_additions(self):
        patch = (
            '--- a/x.cc\n+++ b/x.cc\n@@ -1,3 +1,3 @@\n context\n--- count;\n+++ total;\n+after\n'
            '--- a/y.cc\n+++ b/y.cc\n@@ -1 +1 @@\n+why\n')
        self.assertEqual(added_lines(patch, 'x.cc'), '++ total;\nafter')
        self.assertEqual(added_lines(patch, 'y.cc'), 'why')

    def test_the_hosted_frame_view_answers_every_frame_question_chromium_asks(self):
        header = (LINUX / 'ac_linux_hosted_frame_view.h').read_text()
        for method in ('RestoredMirroredFrameBorderInsets() const override',
                       'GetInputInsets() const override',
                       'GetRestoredClipRegion() const override'):
            self.assertIn(method, header, method)

    def test_a_wayland_page_is_shown_only_once_the_app_attached_it(self):
        host = (LINUX / 'ac_linux_app_host.cc').read_text()
        show = host[host.index('base::DictValue ShowTab('):]
        show = show[:show.index('\n  }\n')]
        self.assertIn('!AppAttachedPage(browser, parent)', show)
        self.assertIn('waiting for the app to attach', show)
        self.assertLess(show.index('AppAttachedPage'), show.index('PlacePage('))


    def test_a_page_focused_before_its_first_show_gets_the_keyboard_once_shown(self):
        host = (LINUX / 'ac_linux_app_host.cc').read_text()
        keyboard = host[host.index('bool SetNativeKeyboard('):]
        keyboard = keyboard[:keyboard.index('\n  }\n')]
        self.assertIn('wanted_keyboard_pages_.Want(window_handle, target ? page : 0)', keyboard)
        self.assertLess(keyboard.index('HostedBrowserWithSurface(page)'),
                        keyboard.index('wanted_keyboard_pages_.Want('))
        self.assertLess(keyboard.index('wanted_keyboard_pages_.Want('),
                        keyboard.index('SetWaylandPageKeyboard(target, true)'))
        show = host[host.index('base::DictValue ShowTab('):]
        show = show[:show.index('\n  }\n')]
        self.assertIn('wanted_keyboard_pages_.Wants(', show)
        self.assertLess(show.index('ApplyPlacement(browser, hosted, parent)'),
                        show.index('wanted_keyboard_pages_.Wants('))
        self.assertLess(show.index('hosted.parent = parent'),
                        show.index('wanted_keyboard_pages_.Wants('))
        self.assertIn('wanted_keyboard_pages_.ForgetPage(page)', host)
        self.assertIn('wanted_keyboard_pages_.ForgetWindow(window_handle)', host)

    def test_focus_moving_to_a_pending_page_releases_the_shown_page_at_once(self):
        host = (LINUX / 'ac_linux_app_host.cc').read_text()
        keyboard = host[host.index('bool SetNativeKeyboard('):]
        keyboard = keyboard[:keyboard.index('\n  }\n')]
        pending = keyboard[keyboard.index('KeyboardRequest::kReleaseOtherPagesUntilShown'):]
        pending = pending[:pending.index('return true;')]
        self.assertIn('ReleasePageKeyboards(window_handle, target)', pending)
        self.assertIn('ReleasePageKeyboards(window_handle, nullptr)', keyboard)
        self.assertIn('state.shown = !hosted.shown.empty()', keyboard)
        self.assertIn('state.attached_here = WaylandPageAttachedTo(target, window_handle)', keyboard)
        self.assertIn('PlanKeyboardRequest(state)', keyboard)
        release = host[host.index('void ReleasePageKeyboards('):]
        release = release[:release.index('\n  }\n')]
        self.assertIn('browser != keep && hosted.parent == window_handle', release)
        self.assertIn('++hosted.focus_generation', release)
        self.assertIn('SetWaylandPageKeyboard(browser, false)', release)

if __name__ == '__main__':
    unittest.main()
