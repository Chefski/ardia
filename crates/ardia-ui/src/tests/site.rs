use gpui::TestAppContext;

use crate::mock::HostCall;
use crate::msg::Msg;
use crate::site::model::{
    AutofillAsk, BlockedPopupItem, DeviceAsk, DeviceOptionView, EngineOfferAsk, ExternalAppAsk,
    HiddenElement, HiddenList, PageSelection, PasswordAsk, PermissionAsk, PopupsAnswer,
    SelectionRect, SettingValue, SiteBlocker, SiteSettings,
};
use crate::site::{SiteAnswer, SiteMsg, SitePage, SitePanel};
use crate::tests::support::Browser;
use ardia_state::windows::Popover;

fn web_browser(cx: &mut TestAppContext) -> (Browser, ardia_state::TabId) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "https://news.example/story");
    (browser, tab)
}

fn send(browser: &Browser, cx: &mut TestAppContext, msg: Msg) {
    browser
        .handle
        .update(cx, |view, window, cx| view.handle(msg, window, cx))
        .expect("open");
    cx.run_until_parked();
}

fn answers(browser: &Browser) -> Vec<SiteAnswer> {
    browser
        .host
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            HostCall::SiteAnswer(_, answer) => Some(answer),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn permission_prompt_reads_and_answers_like_the_old_one(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab,
        Some(SitePage {
            permission: Some(PermissionAsk {
                id: "req-7".into(),
                origin: "https://meet.example".into(),
                permissions: vec!["camera".into(), "microphone".into()],
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "site-permission-prompt").is_some());
    browser.click(cx, "prompt-allow");
    assert!(browser.host.calls().iter().any(|call| matches!(
        call,
        HostCall::Permission { request, result: ardia_engine::PermissionResult::Accept, remember: true }
            if request == "req-7"
    )));
}

#[gpui::test]
fn password_update_offers_username_choices(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab,
        Some(SitePage {
            password: Some(PasswordAsk {
                origin: "https://login.example".into(),
                username: "ada".into(),
                usernames: vec!["ada".into(), "grace".into()],
                update: true,
                ..PasswordAsk::default()
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "password-never").is_none());
    browser.click(cx, "password-choice:1");
    browser.click(cx, "password-save");
    assert!(browser.host.calls().iter().any(|call| matches!(
        call,
        HostCall::Password { action, username: Some(name), .. } if action == "update" && name == "grace"
    )));
}

#[gpui::test]
fn autofill_external_app_and_engine_offer_answer(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab.clone(),
        Some(SitePage {
            autofill: Some(AutofillAsk {
                id: 9,
                kind: "saveCard".into(),
                title: "Save card?".into(),
                accept: "Save".into(),
                decline: "No Thanks".into(),
                lines: vec!["Visa •••• 4242".into()],
                ..AutofillAsk::default()
            }),
            external_app: Some(ExternalAppAsk {
                id: "x1".into(),
                title: "Open Zoom?".into(),
                remember: Some("Always allow zoom.us to open Zoom".into()),
                ..ExternalAppAsk::default()
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    browser.click(cx, "autofill-fill");
    assert!(browser.host.calls().iter().any(|call| matches!(
        call,
        HostCall::Autofill { prompt: 9, action, .. } if action == "accept"
    )));
    browser.click(cx, "external-app-remember");
    browser.click(cx, "external-app-open");
    browser.host.set_site_page(
        tab,
        Some(SitePage {
            engine_offer: Some(EngineOfferAsk {
                site: "https://tv.example".into(),
                host: "tv.example".into(),
                can_remember: true,
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    browser.click(cx, "engine-offer-remember");
    browser.click(cx, "engine-offer-stay");
    let answers = answers(&browser);
    assert!(answers.contains(&SiteAnswer::ExternalApp {
        id: "x1".into(),
        open: true,
        remember: true,
    }));
    assert!(answers.contains(&SiteAnswer::EngineOffer {
        accept: false,
        remember: true
    }));
}

#[gpui::test]
fn external_app_remember_label_wraps_inside_the_prompt(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab,
        Some(SitePage {
            external_app: Some(ExternalAppAsk {
                id: "music-label".into(),
                title: "Open Music?".into(),
                remember: Some(
                    "Always allow http://127.0.0.1:43885 to open links of this type in Music"
                        .into(),
                ),
                ..ExternalAppAsk::default()
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    let prompt = browser
        .bounds(cx, "site-external-app-prompt")
        .expect("the same-tab prompt");
    let label = browser
        .bounds(cx, "external-app-remember-label")
        .expect("the checkbox label");
    let open = browser.bounds(cx, "external-app-open").expect("Open");
    assert!(
        label.right() <= prompt.right() - gpui::px(16.),
        "the complete label must stay within the prompt inset: {label:?}, {prompt:?}"
    );
    assert!(label.size.height > gpui::px(20.), "the long label wraps");
    assert!(label.bottom() < open.top(), "buttons stay below the label");
    browser.click(cx, "external-app-remember");
    browser.click(cx, "external-app-open");
    assert!(answers(&browser).iter().any(|answer| matches!(
        answer,
        SiteAnswer::ExternalApp {
            open: true,
            remember: true,
            ..
        }
    )));
}

#[gpui::test]
fn device_chooser_selects_then_connects(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab,
        Some(SitePage {
            device: Some(DeviceAsk {
                id: 4,
                title: "news.example wants to pair".into(),
                options: vec![
                    DeviceOptionView {
                        name: "Keyboard".into(),
                        ..DeviceOptionView::default()
                    },
                    DeviceOptionView {
                        name: "Mouse".into(),
                        paired: true,
                        ..DeviceOptionView::default()
                    },
                ],
                can_refresh: true,
                ..DeviceAsk::default()
            }),
            ..SitePage::default()
        }),
    );
    browser.redraw(cx);
    browser.click(cx, "device-connect");
    assert!(answers(&browser).is_empty());
    browser.click(cx, "device:1");
    browser.click(cx, "device-connect");
    browser.click(cx, "device-rescan");
    let answers = answers(&browser);
    assert!(answers.contains(&SiteAnswer::ChooseDevice {
        chooser: 4,
        index: 1
    }));
    assert!(answers.contains(&SiteAnswer::RescanDevices(4)));
}

#[gpui::test]
fn site_controls_show_live_settings_and_expand(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_panel(
        tab.clone(),
        SitePanel {
            settings: Some(SiteSettings::from_json(&serde_json::json!({
                "camera": {"value": "allow", "isDefault": false},
                "location": {"value": "ask", "isDefault": true}
            }))),
            blocker: Some(SiteBlocker {
                enabled: true,
                allowed: false,
            }),
            ..SitePanel::default()
        },
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    assert!(browser.bounds(cx, "site-controls").is_some());
    assert!(browser.bounds(cx, "site-permission:camera").is_some());
    assert!(browser.bounds(cx, "site-permission:location").is_none());
    assert!(
        browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::RefreshSitePanel(known) if *known == tab))
    );
    browser.click(cx, "site-blocker");
    assert!(answers(&browser).contains(&SiteAnswer::SetBlocking(false)));
    browser.click(cx, "site-more");
    assert!(browser.bounds(cx, "site-other:location").is_some());
    assert!(browser.bounds(cx, "site-settings").is_some());
    browser.click(cx, "site-connection");
    assert!(browser.bounds(cx, "site-connection-row").is_some());
    assert!(browser.bounds(cx, "site-settings").is_none());
}

#[gpui::test]
fn permission_menu_sets_the_chosen_value(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_panel(
        tab.clone(),
        SitePanel {
            settings: Some(SiteSettings::from_json(&serde_json::json!({
                "camera": {"value": "allow", "isDefault": false}
            }))),
            ..SitePanel::default()
        },
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-permission:camera");
    let entries = browser.view(cx, |view| view.ui.menu.clone());
    assert!(matches!(
        entries,
        Some((crate::msg::MenuTarget::Site(_), _))
    ));
    send(
        &browser,
        cx,
        Msg::Site(SiteMsg::Answer(
            tab,
            SiteAnswer::SetPermission {
                kind: "camera".into(),
                value: SettingValue::Block,
            },
        )),
    );
    assert!(answers(&browser).contains(&SiteAnswer::SetPermission {
        kind: "camera".into(),
        value: SettingValue::Block
    }));
}

#[gpui::test]
fn blocked_popups_and_hidden_elements_panels(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_page(
        tab.clone(),
        Some(SitePage {
            popups: vec![BlockedPopupItem {
                id: "pop-1".into(),
                url: "https://ads.example/x".into(),
                origin: "https://news.example".into(),
            }],
            ..SitePage::default()
        }),
    );
    browser.host.set_site_panel(
        tab,
        SitePanel {
            hidden: Some(HiddenList {
                host: "news.example".into(),
                elements: vec![
                    HiddenElement {
                        filter: "news.example##.ad".into(),
                        host: "news.example".into(),
                        selector: ".ad".into(),
                        session: false,
                    },
                    HiddenElement {
                        filter: "news.example##.promo".into(),
                        host: "news.example".into(),
                        selector: ".promo".into(),
                        session: true,
                    },
                ],
            }),
            ..SitePanel::default()
        },
    );
    send(&browser, cx, Msg::TogglePopover(Popover::BlockedPopups));
    browser.click(cx, "popups-allow");
    assert!(answers(&browser).contains(&SiteAnswer::Popups(PopupsAnswer::AlwaysAllow)));
    send(
        &browser,
        cx,
        Msg::TogglePopover(Popover::Custom("hiddenElements".into())),
    );
    assert!(browser.bounds(cx, "site-hidden-elements").is_some());
    browser.click(cx, "hidden-show-all");
    assert!(answers(&browser).contains(&SiteAnswer::RestoreHidden(vec![
        "news.example##.ad".into(),
        "news.example##.promo".into()
    ])));
}

#[gpui::test]
fn zoom_bubble_opens_on_keyboard_zoom_and_closes_itself(cx: &mut TestAppContext) {
    let (browser, _tab) = web_browser(cx);
    send(&browser, cx, Msg::command("zoomIn"));
    let open = |browser: &Browser| {
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone())
    };
    assert_eq!(open(&browser), Some(Popover::Zoom));
    assert!(browser.bounds(cx, "site-zoom-panel").is_some());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1600));
    cx.run_until_parked();
    assert_eq!(open(&browser), None);
}

#[gpui::test]
fn clicking_the_zoom_indicator_under_the_bubble_keeps_the_popover_open(cx: &mut TestAppContext) {
    let (browser, _tab) = web_browser(cx);
    send(&browser, cx, Msg::command("zoomIn"));
    let open = |browser: &Browser| {
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone())
    };
    assert_eq!(open(&browser), Some(Popover::Zoom));
    assert!(browser.view(cx, |view| view.site.zoom_bubble));
    send(&browser, cx, Msg::TogglePopover(Popover::Zoom));
    assert_eq!(
        open(&browser),
        Some(Popover::Zoom),
        "the click closed the bubble"
    );
    assert!(!browser.view(cx, |view| view.site.zoom_bubble));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1600));
    cx.run_until_parked();
    assert_eq!(
        open(&browser),
        Some(Popover::Zoom),
        "the promoted popover timed out"
    );
    send(&browser, cx, Msg::TogglePopover(Popover::Zoom));
    assert_eq!(open(&browser), None);
}

#[gpui::test]
fn command_scroll_zoom_shows_the_zoom_bubble(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    let open = |browser: &Browser| {
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone())
    };
    assert_eq!(open(&browser), None);
    browser.host.zoom_by_user(browser.window.clone(), tab);
    cx.run_until_parked();
    assert_eq!(open(&browser), Some(Popover::Zoom));
    assert!(browser.view(cx, |view| view.site.zoom_bubble));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1600));
    cx.run_until_parked();
    assert_eq!(open(&browser), None);
}

#[gpui::test]
fn selection_search_bar_appears_after_its_delay(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_page_selection(
        tab,
        Some(PageSelection {
            text: "rust gpui".into(),
            rect: SelectionRect {
                x: 200.0,
                y: 200.0,
                width: 80.0,
                height: 16.0,
            },
        }),
    );
    send(&browser, cx, Msg::Site(SiteMsg::SelectionChanged));
    assert!(browser.bounds(cx, "selection-bar").is_none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    browser.redraw(cx);
    assert!(browser.bounds(cx, "selection-bar").is_some());
    let before = browser.tab_count();
    browser.click(cx, "selection-search");
    assert_eq!(browser.tab_count(), before + 1);
    assert!(browser.bounds(cx, "selection-bar").is_none());
}

#[gpui::test]
fn scrolling_over_the_selection_search_bar_dismisses_it(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_page_selection(
        tab,
        Some(PageSelection {
            text: "rust gpui".into(),
            rect: SelectionRect {
                x: 200.0,
                y: 200.0,
                width: 80.0,
                height: 16.0,
            },
        }),
    );
    send(&browser, cx, Msg::Site(SiteMsg::SelectionChanged));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    browser.redraw(cx);
    let bar = browser.bounds(cx, "selection-bar").expect("the bar shows");
    let tabs = browser.tab_count();
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        for _ in 0..5 {
            visual.simulate_event(gpui::ScrollEvent {
                position: bar.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(40.))),
                ..Default::default()
            });
            visual.run_until_parked();
        }
    }
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "selection-bar").is_none(),
        "a scroll over the bar hides it"
    );
    assert!(
        answers(&browser).contains(&SiteAnswer::DismissSelection),
        "the app drops the page's selection too, so the bar doesn't return"
    );
    assert_eq!(browser.tab_count(), tabs, "the scroll doesn't search");
}

#[gpui::test]
fn translate_rows_answer_and_open_the_language_menu(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.host.set_site_panel(
        tab,
        SitePanel {
            settings: Some(SiteSettings::default()),
            translate: crate::site::model::TranslateView {
                available: true,
                source: Some("fr".into()),
                translated: false,
                never: false,
                source_name: "French".into(),
                target_name: "English".into(),
            },
            ..SitePanel::default()
        },
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    assert!(browser.bounds(cx, "site-never-translate").is_some());
    browser.click(cx, "site-translate-other");
    let menu = browser.view(cx, |view| view.ui.menu.clone());
    assert!(matches!(
        menu,
        Some((
            crate::msg::MenuTarget::Site(crate::site::menus::SiteMenu::Languages(_)),
            _
        ))
    ));
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    browser.click(cx, "site-translate");
    assert!(answers(&browser).contains(&SiteAnswer::Translate));
}

#[gpui::test]
fn zoom_bubble_opens_with_the_address_field_in_the_sidebar(cx: &mut TestAppContext) {
    let (browser, _tab) = web_browser(cx);
    browser.act(
        cx,
        ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    browser.redraw(cx);
    browser.keys(cx, "cmd-=");
    let open = browser
        .state()
        .window(browser.window.as_str())
        .and_then(|w| w.chrome.popover.clone());
    assert_eq!(open, Some(Popover::Zoom), "⌘= zooms and opens the bubble");
    browser.redraw(cx);
    let panel = browser
        .bounds(cx, "site-zoom-panel")
        .expect("the old app shows its zoom popover over the page");
    let page = browser.bounds(cx, "page").expect("the page");
    assert!(
        page.intersects(&panel) && panel.size.width > gpui::px(40.),
        "the bubble sits on the page: {panel:?} over {page:?}"
    );
}

#[gpui::test]
fn a_zoom_reset_at_100_percent_still_reaches_the_page(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    let resets = |browser: &Browser| {
        browser
            .host
            .calls()
            .into_iter()
            .filter(|call| {
                *call
                    == HostCall::ZoomStep {
                        tab: tab.clone(),
                        direction: 0,
                    }
            })
            .count()
    };
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.0);
    browser.keys(cx, "cmd-0");
    assert_eq!(
        resets(&browser),
        1,
        "⌘0 at 100% still resets the page, which is what clears a trackpad pinch"
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    browser.click(cx, "site-zoom-reset");
    assert_eq!(
        resets(&browser),
        2,
        "Site Controls' Reset at 100% resets the page too"
    );
}

#[gpui::test]
fn command_zero_returns_to_the_default_page_zoom_and_only_other_zooms_show(
    cx: &mut TestAppContext,
) {
    let (browser, tab) = web_browser(cx);
    browser.act(
        cx,
        ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("defaultPageZoom", 1.25)
                .set("addressBarButtons", "always"),
            from_sync: false,
        },
    );
    let zoom = |browser: &Browser| browser.state().tab(tab.as_str()).expect("tab").zoom;
    assert_eq!(
        zoom(&browser),
        1.25,
        "the open page follows the new default"
    );
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "url-zoom").is_none(),
        "the default zoom is not marked as zoomed"
    );
    browser.keys(cx, "cmd-=");
    assert_eq!(zoom(&browser), 1.5);
    send(&browser, cx, Msg::TogglePopover(Popover::Zoom));
    browser.redraw(cx);
    assert!(browser.bounds(cx, "url-zoom").is_some(), "150% is marked");
    browser.keys(cx, "cmd-0");
    assert_eq!(
        zoom(&browser),
        1.25,
        "⌘0 goes back to the default, not 100%"
    );
    browser.keys(cx, "cmd--");
    assert_eq!(zoom(&browser), 1.1);
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    browser.click(cx, "site-zoom-reset");
    assert_eq!(
        zoom(&browser),
        1.25,
        "Site Controls' Reset goes to the default too"
    );
}

#[gpui::test]
fn a_menu_zoom_handed_to_the_window_zooms_once_and_shows_the_bubble(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    let zooms = |browser: &Browser| {
        browser
            .host
            .calls()
            .into_iter()
            .filter(|call| matches!(call, HostCall::ZoomStep { tab: t, .. } if *t == tab))
            .count()
    };
    let before = zooms(&browser);
    browser.act(
        cx,
        ardia_state::Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(Popover::Custom("command:zoomIn".into())),
        },
    );
    browser.redraw(cx);
    assert_eq!(zooms(&browser), before + 1, "the page zooms once");
    let open = browser
        .state()
        .window(browser.window.as_str())
        .and_then(|w| w.chrome.popover.clone());
    assert_eq!(
        open,
        Some(Popover::Zoom),
        "and the bubble shows, as for ⌘= in the window"
    );
}

#[gpui::test]
fn the_toolbar_translate_button_toggles_and_opens_its_menu(cx: &mut TestAppContext) {
    let (browser, tab) = web_browser(cx);
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "url-translate").is_none(),
        "a page in your language has no translate button"
    );
    let offered = crate::site::model::TranslateView {
        available: true,
        source: Some("fr".into()),
        translated: false,
        never: false,
        source_name: "French".into(),
        target_name: "English".into(),
    };
    browser.host.set_site_panel(
        tab.clone(),
        SitePanel {
            translate: offered.clone(),
            ..SitePanel::default()
        },
    );
    send(&browser, cx, Msg::UrlHover(true));
    browser.redraw(cx);
    browser.click(cx, "url-translate");
    assert!(answers(&browser).contains(&SiteAnswer::ToggleTranslation));
    let bounds = browser
        .bounds(cx, "url-translate")
        .expect("translate button");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(
        bounds.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.simulate_mouse_up(
        bounds.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    let menu = browser.view(cx, |view| view.ui.menu.clone());
    assert!(matches!(
        menu,
        Some((
            crate::msg::MenuTarget::Site(crate::site::menus::SiteMenu::Translate(ref on)),
            _
        )) if *on == tab
    ));
    send(&browser, cx, Msg::Menu(None));
    send(&browser, cx, Msg::UrlHover(false));
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "url-translate").is_none(),
        "it waits for the pointer while the page isn't translated"
    );
    browser.host.set_site_panel(
        tab,
        SitePanel {
            translate: crate::site::model::TranslateView {
                translated: true,
                ..offered
            },
            ..SitePanel::default()
        },
    );
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "url-translate").is_some(),
        "a translated page keeps its button so you can show the original"
    );
}
