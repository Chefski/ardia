#[cfg(target_os = "macos")]
mod mac {
    use std::path::PathBuf;
    use std::sync::Arc;

    use ardia_state::model::TabLayout;
    use ardia_state::settings::SettingsPatch;
    use ardia_state::windows::WindowKind;
    use ardia_state::{Action, NewTab, TabId, WindowId};
    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent,
        MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    };

    use ardia_ui::mock::MockUiHost;
    use ardia_ui::pages::bookmarks::edits;
    use ardia_ui::{OpenWindowTarget, UiHost, bind_global_keybindings, open_browser_window};

    struct Shot {
        cx: HeadlessAppContext,
        host: Arc<MockUiHost>,
        window: WindowId,
        handle: AnyWindowHandle,
    }

    impl Shot {
        fn open(prepare: impl FnOnce(&MockUiHost, &WindowId)) -> Shot {
            let platform = gpui_platform::current_platform(true);
            let mut cx = HeadlessAppContext::with_platform(
                platform.text_system(),
                Arc::new(()),
                gpui_platform::current_headless_renderer,
            );
            cx.update(bind_global_keybindings);
            let host = MockUiHost::fresh();
            let window = host
                .open_window(WindowKind::Main, Some("https://example.com/docs/start"))
                .expect("a window");
            prepare(&host, &window);
            let shared: Arc<dyn UiHost> = host.clone();
            let handle = cx
                .update(|cx| {
                    open_browser_window(
                        shared,
                        OpenWindowTarget {
                            window_id: window.clone(),
                            ..OpenWindowTarget::default()
                        },
                        cx,
                    )
                })
                .expect("the window opens");
            let mut shot = Shot {
                cx,
                host,
                window,
                handle,
            };
            shot.settle();
            shot
        }

        fn settle(&mut self) {
            for _ in 0..30 {
                self.cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(16));
                self.cx
                    .update_window(self.handle, |_, window, _| window.refresh())
                    .expect("the window is open");
            }
            self.cx.run_until_parked();
        }

        fn act(&mut self, action: Action) {
            self.host.dispatch(action);
            self.settle();
        }

        fn pointer(&mut self, at: Point<Pixels>) {
            self.cx
                .update_window(self.handle, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: at,
                            pressed_button: None,
                            modifiers: Modifiers::none(),
                        }),
                        cx,
                    );
                })
                .expect("the window is open");
            self.settle();
        }

        fn save(&mut self, name: &str, top: u32, height: u32) {
            let image = self
                .cx
                .capture_screenshot(self.handle)
                .expect("an offscreen render");
            let scale = image.width() as f32
                / self
                    .cx
                    .update_window(self.handle, |_, window, _| {
                        f32::from(window.viewport_size().width)
                    })
                    .expect("the window is open");
            let y = (top as f32 * scale) as u32;
            let h = ((height as f32 * scale) as u32).min(image.height() - y);
            let crop = image::imageops::crop_imm(&image, 0, y, image.width(), h).to_image();
            let dir = PathBuf::from(
                std::env::var("ARDIA_SHOTS").unwrap_or_else(|_| "/tmp/ardia-shots".into()),
            );
            std::fs::create_dir_all(&dir).expect("the shots folder");
            let label = std::env::var("ARDIA_SHOT_LABEL").unwrap_or_else(|_| "now".into());
            let path = dir.join(format!("{name}-{label}.png"));
            crop.save(&path).expect("the png is written");
            eprintln!("wrote {}", path.display());
        }

        fn film_frame(&mut self, name: &str, n: usize, width: u32, height: u32) {
            self.cx
                .update_window(self.handle, |_, window, _| window.refresh())
                .expect("the window is open");
            self.cx.run_until_parked();
            let image = self
                .cx
                .capture_screenshot(self.handle)
                .expect("an offscreen render");
            let scale = image.width() as f32
                / self
                    .cx
                    .update_window(self.handle, |_, window, _| {
                        f32::from(window.viewport_size().width)
                    })
                    .expect("the window is open");
            let w = ((width as f32 * scale) as u32).min(image.width());
            let h = ((height as f32 * scale) as u32).min(image.height());
            let crop = image::imageops::crop_imm(&image, 0, 0, w, h).to_image();
            let dir = PathBuf::from(
                std::env::var("ARDIA_SHOTS").unwrap_or_else(|_| "/tmp/ardia-shots".into()),
            );
            std::fs::create_dir_all(&dir).expect("the shots folder");
            let label = std::env::var("ARDIA_SHOT_LABEL").unwrap_or_else(|_| "now".into());
            let path = dir.join(format!("{name}-{label}-{n:02}.png"));
            crop.save(&path).expect("the png is written");
        }
    }

    fn shoot_a_hovered_strip_tab() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| {
            host.dispatch(Action::SetTabLayout {
                window: Some(window.clone()),
                layout: TabLayout::Top,
            });
            for n in 0..12 {
                let outcome = host
                    .store()
                    .dispatch(Action::NewTab {
                        window: window.clone(),
                        tab: NewTab {
                            url: Some(format!("https://w59.example/{n}")),
                            ..NewTab::default()
                        },
                    })
                    .expect("a new tab");
                if let Some(tab) = outcome.tab {
                    host.dispatch(Action::UpdatePage {
                        tab: tab.clone(),
                        update: ardia_state::actions::PageUpdate {
                            title: Some("New Tab Title Long Enough".into()),
                            ..Default::default()
                        },
                    });
                    tabs.push(tab);
                }
            }
        });
        let hovered = tabs[3].clone();
        let anchor = ardia_ui::sidebar::strip_hover::with(shot.window.as_str(), |s| {
            s.anchors.get(&hovered).copied()
        })
        .expect("the chip is placed");
        shot.pointer(anchor.center());
        shot.save("strip-hovered-tab", 0, 60);
    }

    fn shoot_the_bookmarks_bar_on_a_light_site_in_a_dark_window() {
        let mut shot = Shot::open(|host, _| {
            host.dispatch(Action::UpdateSettings {
                patch: SettingsPatch::new()
                    .set("bookmarksBar", "always")
                    .set("appearance", "dark"),
                from_sync: false,
            });
        });
        let profile = shot
            .host
            .store()
            .snapshot()
            .window(shot.window.as_str())
            .map(|w| ardia_ui::bookmarks_bar::bookmark_profile(&w.profile_id))
            .expect("the window's profile");
        edits::add_url_to_bar(
            shot.host.store(),
            &profile,
            "W59 Index",
            "http://127.0.0.1:8753/",
        )
        .expect("a bookmark");
        edits::add_url_to_bar(
            shot.host.store(),
            &profile,
            "W59 Lettered",
            "https://w59.example/",
        )
        .expect("a bookmark");
        let tab = shot
            .host
            .store()
            .snapshot()
            .active_tab(shot.window.as_str())
            .map(|t| t.id.clone())
            .expect("an active tab");
        shot.act(Action::UpdatePage {
            tab,
            update: ardia_state::actions::PageUpdate {
                theme_color: Some(Some(ardia_theme::RgbaColor::WHITE)),
                ..Default::default()
            },
        });
        shot.save("bookmarks-bar-light-site-dark-window", 0, 110);
    }

    fn titled_tabs(host: &MockUiHost, window: &WindowId, count: usize) -> Vec<TabId> {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("newTabPosition", "nextToCurrent")
                .set("appearance", "dark"),
            from_sync: false,
        });
        (0..count)
            .filter_map(|n| {
                let tab = host
                    .store()
                    .dispatch(Action::NewTab {
                        window: window.clone(),
                        tab: NewTab {
                            url: Some(format!("https://w63.example/{n}")),
                            ..NewTab::default()
                        },
                    })
                    .expect("a new tab")
                    .tab?;
                host.dispatch(Action::UpdatePage {
                    tab: tab.clone(),
                    update: ardia_state::actions::PageUpdate {
                        title: Some(format!("Tab {}", n + 1)),
                        ..Default::default()
                    },
                });
                Some(tab)
            })
            .collect()
    }

    struct Film {
        name: &'static str,
        lead: Option<Action>,
        act: Action,
        frames: usize,
        width: u32,
        height: u32,
    }

    fn roll(shot: &mut Shot, film: Film) {
        let frame = std::time::Duration::from_micros(16_667);
        ardia_ui::sidebar::motion_clock::step_by_hand();
        for _ in 0..15 {
            ardia_ui::sidebar::motion_clock::advance(frame);
            shot.film_frame(film.name, 0, film.width, film.height);
        }
        if let Some(lead) = film.lead {
            shot.host.dispatch(lead);
            for _ in 0..3 {
                ardia_ui::sidebar::motion_clock::advance(frame);
                shot.film_frame(film.name, 0, film.width, film.height);
            }
        }
        shot.host.dispatch(film.act);
        for n in 1..=film.frames {
            shot.film_frame(film.name, n, film.width, film.height);
            ardia_ui::sidebar::motion_clock::advance(frame);
        }
        ardia_ui::sidebar::motion_clock::run_freely();
    }

    fn film_a_new_tab_opening_next_to_the_current_one() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 9));
        shot.act(Action::ActivateTab {
            tab: tabs[3].clone(),
        });
        let window = shot.window.clone();
        roll(
            &mut shot,
            Film {
                name: "new-tab-insert",
                lead: None,
                act: Action::NewTab {
                    window,
                    tab: NewTab::default(),
                },
                frames: 14,
                width: 200,
                height: 560,
            },
        );
    }

    fn film_a_group_folding_right_after_a_new_tab() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 6));
        shot.act(Action::CreateGroup {
            tabs: vec![tabs[1].clone(), tabs[2].clone()],
            name: "Reading".into(),
        });
        shot.act(Action::ActivateTab {
            tab: tabs[4].clone(),
        });
        let group = shot
            .host
            .store()
            .snapshot()
            .group_of(tabs[1].as_str())
            .map(|g| g.id.clone())
            .expect("the group");
        let window = shot.window.clone();
        roll(
            &mut shot,
            Film {
                name: "fold-after-new-tab",
                lead: Some(Action::NewTab {
                    window,
                    tab: NewTab::default(),
                }),
                act: Action::UpdateGroup {
                    group,
                    patch: ardia_state::actions::GroupPatch {
                        collapsed: Some(true),
                        ..Default::default()
                    },
                },
                frames: 14,
                width: 200,
                height: 460,
            },
        );
    }

    fn film_a_group_folding(name: &'static str, active: Option<usize>, unfold: bool) {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 7));
        shot.act(Action::CreateGroup {
            tabs: vec![tabs[1].clone(), tabs[2].clone(), tabs[3].clone()],
            name: "Reading".into(),
        });
        shot.act(Action::ActivateTab {
            tab: tabs[active.map_or(5, |ix| ix + 1)].clone(),
        });
        let group = shot
            .host
            .store()
            .snapshot()
            .group_of(tabs[1].as_str())
            .map(|g| g.id.clone())
            .expect("the group");
        let fold = |collapsed| Action::UpdateGroup {
            group: group.clone(),
            patch: ardia_state::actions::GroupPatch {
                collapsed: Some(collapsed),
                ..Default::default()
            },
        };
        if unfold {
            shot.act(fold(true));
        }
        roll(
            &mut shot,
            Film {
                name,
                lead: None,
                act: fold(!unfold),
                frames: 12,
                width: 200,
                height: 400,
            },
        );
    }

    fn film_folding_a_group_holding_the_active_tab() {
        film_a_group_folding("fold-holding-active", Some(0), false);
    }

    fn film_unfolding_a_group_holding_the_active_tab() {
        film_a_group_folding("unfold-holding-active", Some(0), true);
    }

    fn film_folding_a_group_with_the_active_tab_outside() {
        film_a_group_folding("fold-active-outside", None, false);
    }

    fn film_the_sidebar_closing() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 6));
        shot.act(Action::ActivateTab {
            tab: tabs[3].clone(),
        });
        let window = shot.window.clone();
        roll(
            &mut shot,
            Film {
                name: "sidebar-close",
                lead: None,
                act: Action::ToggleSidebar { window },
                frames: 14,
                width: 260,
                height: 460,
            },
        );
    }

    enum Step {
        Down(Point<Pixels>),
        Move(Point<Pixels>),
        Up(Point<Pixels>),
        Wait(usize),
    }

    fn mouse(shot: &mut Shot, input: PlatformInput) {
        shot.cx
            .update_window(shot.handle, |_, window, cx| {
                window.dispatch_event(input, cx);
            })
            .expect("the window is open");
        shot.cx.run_until_parked();
    }

    fn drive(shot: &mut Shot, name: &str, steps: Vec<Step>, width: u32, height: u32) {
        let frame = std::time::Duration::from_micros(16_667);
        let mut n = 0;
        let tick = |shot: &mut Shot, n: &mut usize| {
            std::thread::sleep(frame);
            ardia_ui::sidebar::motion_clock::advance(frame);
            *n += 1;
            shot.film_frame(name, *n, width, height);
        };
        ardia_ui::sidebar::motion_clock::step_by_hand();
        shot.film_frame(name, 0, width, height);
        for step in steps {
            match step {
                Step::Down(at) => mouse(
                    shot,
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers: Modifiers::none(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                ),
                Step::Move(at) => mouse(
                    shot,
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: at,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::none(),
                    }),
                ),
                Step::Up(at) => mouse(
                    shot,
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers: Modifiers::none(),
                        click_count: 1,
                    }),
                ),
                Step::Wait(frames) => {
                    for _ in 0..frames {
                        tick(shot, &mut n);
                    }
                    continue;
                }
            }
            tick(shot, &mut n);
        }
        ardia_ui::sidebar::motion_clock::run_freely();
    }

    fn placed(shot: &mut Shot, key: &str) -> (f32, f32, f32) {
        shot.settle();
        ardia_ui::sidebar::list_motion::row_frames(shot.window.as_str())
            .into_iter()
            .find(|(id, ..)| id.as_str() == key)
            .map(|(_, top, left, width)| (top, left, width))
            .unwrap_or_else(|| panic!("row {key} is placed"))
    }

    fn row_centre(shot: &mut Shot, key: &str) -> Point<Pixels> {
        let (top, left, width) = placed(shot, key);
        let height = ardia_theme::layout::sidebar::row_height();
        gpui::point(gpui::px(left + width / 2.0), gpui::px(top + height / 2.0))
    }

    fn chip_centre(shot: &mut Shot, split_key: &str, index: usize, panes: usize) -> Point<Pixels> {
        let (top, left, width) = placed(shot, split_key);
        let inset = 4.0;
        let gap = 4.0;
        let chip = (width - inset * 2.0 - gap * (panes as f32 - 1.0)) / panes as f32;
        let height = ardia_theme::layout::sidebar::row_height();
        gpui::point(
            gpui::px(left + inset + index as f32 * (chip + gap) + chip / 2.0),
            gpui::px(top + height / 2.0),
        )
    }

    fn nudge(at: Point<Pixels>, x: f32, y: f32) -> Point<Pixels> {
        gpui::point(at.x + gpui::px(x), at.y + gpui::px(y))
    }

    fn path(from: Point<Pixels>, to: Point<Pixels>, steps: usize) -> Vec<Step> {
        (1..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                Step::Move(gpui::point(
                    from.x + (to.x - from.x) * t,
                    from.y + (to.y - from.y) * t,
                ))
            })
            .collect()
    }

    fn film_holding_a_tab_on_another() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 6));
        shot.act(Action::ActivateTab {
            tab: tabs[4].clone(),
        });
        let from = row_centre(&mut shot, tabs[5].as_str());
        let onto = row_centre(&mut shot, tabs[1].as_str());
        let lifted = nudge(from, 0.0, -12.0);
        let mut steps = vec![Step::Down(from), Step::Move(lifted)];
        steps.extend(path(lifted, onto, 8));
        steps.push(Step::Wait(6));
        steps.push(Step::Wait(12));
        steps.push(Step::Move(nudge(onto, 1.0, 0.0)));
        steps.push(Step::Wait(6));
        steps.push(Step::Up(nudge(onto, 1.0, 0.0)));
        steps.push(Step::Wait(14));
        drive(&mut shot, "hold-on-tab", steps, 220, 420);
    }

    fn film_a_row_dropped_under_a_pinned_group() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 5));
        shot.act(Action::GroupTabs {
            tabs: vec![tabs[0].clone(), tabs[1].clone()],
            name: "Work".into(),
            pinned: true,
        });
        shot.act(Action::ActivateTab {
            tab: tabs[3].clone(),
        });
        let last = row_centre(&mut shot, tabs[1].as_str());
        let from = row_centre(&mut shot, tabs[4].as_str());
        let list_top = ardia_ui::sidebar::list_motion::row_frames(shot.window.as_str())
            .into_iter()
            .filter(|(id, ..)| *id != tabs[0] && *id != tabs[1] && !id.as_str().starts_with('~'))
            .map(|(_, top, ..)| top)
            .fold(f32::MAX, f32::min);
        let under = gpui::point(last.x, gpui::px(list_top - 8.0));
        let lifted = nudge(from, 0.0, -12.0);
        let mut steps = vec![Step::Down(from), Step::Move(lifted)];
        steps.extend(path(lifted, under, 16));
        steps.push(Step::Wait(10));
        steps.push(Step::Up(under));
        steps.push(Step::Wait(14));
        drive(&mut shot, "drop-under-pinned-group", steps, 220, 420);
    }

    fn split_film_stage() -> (Shot, Vec<TabId>, String) {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 6));
        shot.act(Action::SplitTabs {
            tabs: vec![tabs[1].clone(), tabs[2].clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        });
        shot.act(Action::ActivateTab {
            tab: tabs[4].clone(),
        });
        let split = shot
            .host
            .store()
            .snapshot()
            .split_of(tabs[1].as_str())
            .map(|s| format!("~split:{}", s.id.as_str()))
            .expect("the split");
        (shot, tabs, split)
    }

    fn shoot_the_tab_switcher_over_a_split() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 4));
        shot.act(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("tabSwitcherOrder", "recent")
                .set("tabSwitcherView", "thumbnails"),
            from_sync: false,
        });
        shot.act(Action::SplitTabs {
            tabs: vec![tabs[1].clone(), tabs[2].clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        });
        for tab in [&tabs[3], &tabs[0], &tabs[1], &tabs[2]] {
            shot.act(Action::ActivateTab { tab: tab.clone() });
        }
        shot.cx
            .update_window(shot.handle, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke::parse("ctrl-tab").expect("a keystroke"),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
            })
            .expect("the window is open");
        shot.settle();
        assert!(
            ardia_ui::sidebar::tab_switcher::is_open(shot.window.as_str()),
            "the switcher stays open while its keys are held"
        );
        shot.save("tab-switcher-split", 0, 2000);
    }

    fn film_a_split_pane_reordered() {
        let (mut shot, _, split) = split_film_stage();
        let a = chip_centre(&mut shot, &split, 0, 2);
        let b = chip_centre(&mut shot, &split, 1, 2);
        let lifted = nudge(a, 14.0, 0.0);
        let mut steps = vec![Step::Down(a), Step::Move(lifted)];
        steps.extend(path(lifted, b, 8));
        steps.push(Step::Wait(8));
        steps.push(Step::Up(b));
        steps.push(Step::Wait(10));
        drive(&mut shot, "split-pane-reorder", steps, 220, 420);
    }

    fn film_a_split_pane_dragged_out() {
        let (mut shot, tabs, split) = split_film_stage();
        let a = chip_centre(&mut shot, &split, 0, 2);
        let onto = nudge(row_centre(&mut shot, tabs[4].as_str()), 0.0, 8.0);
        let lifted = nudge(a, 0.0, 14.0);
        let mut steps = vec![Step::Down(a), Step::Move(lifted)];
        steps.extend(path(lifted, onto, 10));
        steps.push(Step::Wait(8));
        steps.push(Step::Up(onto));
        steps.push(Step::Wait(14));
        drive(&mut shot, "split-pane-drag-out", steps, 220, 420);
    }

    fn bounds_of(shot: &mut Shot, selector: &str) -> gpui::Bounds<Pixels> {
        shot.settle();
        shot.cx
            .update_window(shot.handle, |_, window, _| window.debug_bounds(selector))
            .expect("the window is open")
            .unwrap_or_else(|| panic!("{selector} is drawn"))
    }

    fn film_a_top_app_dragged_into_split_view() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 4));
        shot.act(Action::SetPin {
            tab: tabs[0].clone(),
            pin: Some(ardia_state::model::TabPin::TILE),
        });
        shot.act(Action::ActivateTab {
            tab: tabs[2].clone(),
        });
        let tile = bounds_of(&mut shot, &format!("tile:{}", tabs[0].as_str())).center();
        let page = bounds_of(&mut shot, "page");
        let edge = gpui::point(
            page.origin.x + page.size.width - gpui::px(40.0),
            page.center().y,
        );
        let lifted = nudge(tile, 12.0, 8.0);
        let mut steps = vec![Step::Down(tile), Step::Move(lifted)];
        steps.extend(path(lifted, edge, 16));
        steps.push(Step::Wait(10));
        steps.push(Step::Up(edge));
        steps.push(Step::Wait(30));
        let width = f32::from(page.origin.x + page.size.width) as u32;
        let height = f32::from(page.origin.y + page.size.height) as u32;
        drive(&mut shot, "top-app-split", steps, width, height);
    }

    fn film_a_top_app_held_on_a_sidebar_tab() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| {
            tabs = titled_tabs(host, window, 4);
            host.dispatch(Action::UpdateSettings {
                patch: SettingsPatch::new().set("tabHold", "split"),
                from_sync: false,
            });
        });
        shot.act(Action::SetPin {
            tab: tabs[0].clone(),
            pin: Some(ardia_state::model::TabPin::TILE),
        });
        shot.act(Action::ActivateTab {
            tab: tabs[2].clone(),
        });
        let tile = bounds_of(&mut shot, &format!("tile:{}", tabs[0].as_str())).center();
        let (top, left, width) = placed(&mut shot, tabs[2].as_str());
        let height = ardia_theme::layout::sidebar::row_height();
        let right = gpui::point(gpui::px(left + width * 0.75), gpui::px(top + height / 2.0));
        let lifted = nudge(tile, 0.0, 12.0);
        let mut steps = vec![Step::Down(tile), Step::Move(lifted)];
        steps.extend(path(lifted, right, 12));
        steps.push(Step::Wait(24));
        steps.push(Step::Move(nudge(right, 1.0, 0.0)));
        steps.push(Step::Wait(4));
        steps.push(Step::Up(nudge(right, 1.0, 0.0)));
        steps.push(Step::Wait(30));
        let page = bounds_of(&mut shot, "page");
        let width = f32::from(page.origin.x + page.size.width) as u32;
        let height = f32::from(page.origin.y + page.size.height) as u32;
        drive(&mut shot, "top-app-sidebar-split", steps, width, height);
    }

    fn film_a_pinned_folder_opening() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| tabs = titled_tabs(host, window, 6));
        for tab in &tabs[..4] {
            shot.act(Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::TILE),
            });
        }
        shot.act(Action::AddToTileFolder {
            tabs: tabs[1..4].to_vec(),
            onto: tabs[0].clone(),
            before: None,
        });
        shot.act(Action::ActivateTab {
            tab: tabs[5].clone(),
        });
        let (top, left, width) = placed(&mut shot, tabs[4].as_str());
        let tile = gpui::point(gpui::px(left + width / 2.0), gpui::px(top - 76.0));
        let steps = vec![
            Step::Move(tile),
            Step::Wait(4),
            Step::Down(tile),
            Step::Wait(3),
            Step::Up(tile),
            Step::Wait(14),
        ];
        drive(&mut shot, "pinned-folder-open", steps, 260, 420);
    }

    fn shoot_split_top_apps() {
        for appearance in ["light", "dark"] {
            let mut tabs: Vec<TabId> = Vec::new();
            let mut shot = Shot::open(|host, window| {
                host.dispatch(Action::UpdateSettings {
                    patch: SettingsPatch::new().set("appearance", appearance),
                    from_sync: false,
                });
                for (url, title) in [
                    ("https://mail.example/", "Mail"),
                    ("https://chat.example/a", "Chat"),
                    ("https://chat.example/b", "Chat"),
                    ("https://notes.example/", "Notes"),
                ] {
                    let tab = host
                        .store()
                        .dispatch(Action::NewTab {
                            window: window.clone(),
                            tab: NewTab {
                                url: Some(url.into()),
                                ..NewTab::default()
                            },
                        })
                        .expect("a new tab")
                        .tab
                        .expect("a tab id");
                    host.dispatch(Action::UpdatePage {
                        tab: tab.clone(),
                        update: ardia_state::actions::PageUpdate {
                            title: Some(title.into()),
                            ..Default::default()
                        },
                    });
                    tabs.push(tab);
                }
            });
            for tab in &tabs[..3] {
                shot.act(Action::SetPin {
                    tab: tab.clone(),
                    pin: Some(ardia_state::model::TabPin::TILE),
                });
            }
            shot.act(Action::SplitTabs {
                tabs: vec![tabs[1].clone(), tabs[2].clone()],
                orientation: ardia_state::model::Orientation::Horizontal,
            });
            for (focus, label) in [(1, "left-focused"), (2, "right-focused"), (3, "other-page")] {
                shot.act(Action::ActivateTab {
                    tab: tabs[focus].clone(),
                });
                shot.save(&format!("split-top-apps-{appearance}-{label}"), 0, 240);
            }
        }
    }

    fn shoot_grouping_across_a_nested_group() {
        let mut shot = Shot::open(|host, window| {
            let tabs = titled_tabs(host, window, 4);
            let group = |tabs: Vec<TabId>, name: &str| {
                host.dispatch(Action::GroupTabs {
                    tabs,
                    name: name.into(),
                    pinned: false,
                });
            };
            group(tabs[..3].to_vec(), "Work");
            group(vec![tabs[0].clone(), tabs[1].clone()], "Inner");
            group(vec![tabs[1].clone(), tabs[2].clone()], "Picked");
        });
        shot.settle();
        shot.save("nested-group", 0, 420);
    }

    fn shoot_the_selected_row_resting_and_lifted_in_dark_green() {
        let mut tabs: Vec<TabId> = Vec::new();
        let mut shot = Shot::open(|host, window| {
            tabs = titled_tabs(host, window, 7);
            let profile = host
                .store()
                .snapshot()
                .window(window.as_str())
                .map(|w| w.profile_id.clone())
                .expect("the window's profile");
            host.dispatch(Action::UpdateProfile {
                profile,
                patch: ardia_state::ProfilePatch {
                    color: Some(ardia_theme::ProfileColor::Green),
                    ..Default::default()
                },
            });
        });
        shot.act(Action::ActivateTab {
            tab: tabs[3].clone(),
        });
        shot.film_frame("selected-row-dark-green", 0, 200, 420);
        let from = row_centre(&mut shot, tabs[3].as_str());
        let steps = vec![
            Step::Down(from),
            Step::Move(nudge(from, 0.0, 4.0)),
            Step::Move(nudge(from, 0.0, 8.0)),
            Step::Move(nudge(from, 0.0, 12.0)),
            Step::Wait(24),
        ];
        drive(&mut shot, "lifted-row-dark-green", steps, 200, 420);
        mouse(
            &mut shot,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: nudge(from, 0.0, 12.0),
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
        );
    }

    fn shoot_the_auto_hide_tabs_row_in_settings() {
        for dark in [false, true] {
            let platform = gpui_platform::current_platform(true);
            let mut cx = HeadlessAppContext::with_platform(
                platform.text_system(),
                Arc::new(()),
                gpui_platform::current_headless_renderer,
            );
            cx.update(bind_global_keybindings);
            let host = MockUiHost::fresh();
            host.open_window(WindowKind::Main, Some("https://example.com/docs/start"))
                .expect("a window");
            host.dispatch(Action::UpdateSettings {
                patch: SettingsPatch::new().set("appearance", if dark { "dark" } else { "light" }),
                from_sync: false,
            });
            let shared: Arc<dyn UiHost> = host.clone();
            let handle = cx
                .update(|cx| {
                    ardia_ui::settings::request_pane(ardia_ui::settings::rows::Pane::Tabs, cx);
                    ardia_ui::open_settings_window(shared, cx)
                })
                .expect("settings open");
            let mut shot = Shot {
                cx,
                host,
                window: WindowId::new("settings"),
                handle,
            };
            shot.settle();
            shot.save(
                if dark {
                    "settings-tabs-auto-hide-dark"
                } else {
                    "settings-tabs-auto-hide-light"
                },
                0,
                420,
            );
        }
    }

    fn shoot_sleeping_and_live_tabs_side_by_side() {
        let titles = [
            "Inbox (live)",
            "Quarterly plan (sleeping)",
            "Design review (live)",
            "Release notes (sleeping)",
            "Team calendar (sleeping)",
            "Docs home (live)",
        ];
        for appearance in ["light", "dark"] {
            for (layout, name, width, height) in [
                (TabLayout::Sidebar, "sidebar", 260, 330),
                (TabLayout::Top, "top", 1100, 48),
            ] {
                let mut tabs: Vec<TabId> = Vec::new();
                let mut shot = Shot::open(|host, window| {
                    host.dispatch(Action::SetTabLayout {
                        window: Some(window.clone()),
                        layout,
                    });
                    host.dispatch(Action::UpdateSettings {
                        patch: SettingsPatch::new()
                            .set("appearance", appearance)
                            .set("fadeUnloadedTabs", true)
                            .set("strikeSleepingTabs", false),
                        from_sync: false,
                    });
                    for (n, title) in titles.iter().enumerate() {
                        let tab = host
                            .store()
                            .dispatch(Action::NewTab {
                                window: window.clone(),
                                tab: NewTab {
                                    url: Some(format!("https://sleeping{n}.example/")),
                                    ..NewTab::default()
                                },
                            })
                            .expect("a new tab")
                            .tab;
                        if let Some(tab) = tab {
                            host.dispatch(Action::UpdatePage {
                                tab: tab.clone(),
                                update: ardia_state::actions::PageUpdate {
                                    title: Some((*title).into()),
                                    ..Default::default()
                                },
                            });
                            tabs.push(tab);
                        }
                    }
                });
                shot.act(Action::SleepTabs {
                    tabs: vec![tabs[1].clone(), tabs[3].clone(), tabs[4].clone()],
                });
                shot.film_frame(
                    &format!("sleeping-tabs-{name}-{appearance}"),
                    0,
                    width,
                    height,
                );
            }
        }
    }

    fn shoot_the_theme_editor_hex_field_in_settings() {
        for dark in [false, true] {
            let platform = gpui_platform::current_platform(true);
            let mut cx = HeadlessAppContext::with_platform(
                platform.text_system(),
                Arc::new(()),
                gpui_platform::current_headless_renderer,
            );
            cx.update(bind_global_keybindings);
            let host = MockUiHost::fresh();
            host.open_window(WindowKind::Main, Some("https://example.com/docs/start"))
                .expect("a window");
            host.dispatch(Action::UpdateSettings {
                patch: SettingsPatch::new().set("appearance", if dark { "dark" } else { "light" }),
                from_sync: false,
            });
            let profile = host.store().snapshot().profile_order[0].clone();
            let mut theme =
                ardia_theme::ProfileTheme::starting(ardia_theme::RgbaColor::hex(0x3B82F6));
            theme.look = theme.look.with_stop_color(
                0,
                ardia_theme::ThemeColor::from_rgba(ardia_theme::RgbaColor::hex(0xE0457B)),
            );
            host.dispatch(Action::UpdateProfile {
                profile,
                patch: ardia_state::actions::ProfilePatch {
                    theme: Some(Some(Arc::new(theme))),
                    ..ardia_state::actions::ProfilePatch::default()
                },
            });
            let shared: Arc<dyn UiHost> = host.clone();
            let handle = cx
                .update(|cx| {
                    ardia_ui::settings::request_pane(ardia_ui::settings::rows::Pane::Profiles, cx);
                    ardia_ui::open_settings_window(shared, cx)
                })
                .expect("settings open");
            let mut shot = Shot {
                cx,
                host,
                window: WindowId::new("settings"),
                handle,
            };
            shot.settle();
            let centre = shot
                .cx
                .update_window(handle, |_, window, _| {
                    let size = window.viewport_size();
                    Point::new(size.width * 0.6, size.height * 0.5)
                })
                .expect("the window is open");
            shot.cx
                .update_window(handle, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::Scroll(gpui::ScrollEvent {
                            position: centre,
                            delta: gpui::ScrollDelta::Pixels(Point::new(
                                gpui::px(0.),
                                gpui::px(-450.),
                            )),
                            ..gpui::ScrollEvent::default()
                        }),
                        cx,
                    );
                })
                .expect("the window is open");
            shot.settle();
            let height = shot
                .cx
                .update_window(handle, |_, window, _| {
                    f32::from(window.viewport_size().height) as u32
                })
                .expect("the window is open");
            shot.save(
                if dark {
                    "settings-theme-hex-dark"
                } else {
                    "settings-theme-hex-light"
                },
                0,
                height,
            );
        }
    }

    fn press(shot: &mut Shot, at: Point<Pixels>) {
        for input in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
        ] {
            mouse(shot, input);
        }
        shot.settle();
    }

    fn shoot_tab_speakers() {
        for (look, surface) in [
            ("light", "row"),
            ("dark", "row"),
            ("light", "strip"),
            ("dark", "strip"),
            ("light", "tile"),
            ("dark", "tile"),
        ] {
            let mut tabs: Vec<TabId> = Vec::new();
            let mut shot = Shot::open(|host, window| {
                tabs = titled_tabs(host, window, 3);
                host.dispatch(Action::UpdateSettings {
                    patch: SettingsPatch::new()
                        .set("appearance", look)
                        .set("showTopAppBadges", true),
                    from_sync: false,
                });
                host.dispatch(Action::SetTabLayout {
                    window: Some(window.clone()),
                    layout: if surface == "strip" {
                        TabLayout::Top
                    } else {
                        TabLayout::Sidebar
                    },
                });
                if surface == "tile" {
                    host.dispatch(Action::SetPin {
                        tab: tabs[0].clone(),
                        pin: Some(ardia_state::model::TabPin::TILE),
                    });
                }
                for tab in &tabs[..2] {
                    host.dispatch(Action::UpdatePage {
                        tab: tab.clone(),
                        update: ardia_state::actions::PageUpdate {
                            audible: Some(true),
                            ..Default::default()
                        },
                    });
                }
            });
            let (width, height) = if surface == "strip" {
                (900, 60)
            } else {
                (260, 300)
            };
            let name = format!("speaker-{surface}-{look}");
            let target = tabs[0].clone();
            let speaker = bounds_of(&mut shot, &format!("{surface}-mute:{target}"));
            shot.pointer(speaker.center());
            shot.film_frame(&name, 0, width, height);
            press(&mut shot, speaker.center());
            shot.pointer(speaker.center());
            shot.film_frame(&name, 1, width, height);
            let state = shot.host.store().snapshot();
            eprintln!(
                "{name}: muted {} selected {}",
                state.tab(target.as_str()).is_some_and(|t| t.muted),
                state
                    .active_tab(shot.window.as_str())
                    .is_some_and(|t| t.id == target)
            );
        }
    }

    pub fn main() {
        if std::env::var_os("ARDIA_SHOTS").is_none() {
            eprintln!("shots: set ARDIA_SHOTS=<dir> and ARDIA_SHOT_LABEL=<label> to render them");
            return;
        }
        let films: &[(&str, fn())] = &[
            ("sleeping-tabs", shoot_sleeping_and_live_tabs_side_by_side),
            ("tab-speakers", shoot_tab_speakers),
            (
                "settings-auto-hide",
                shoot_the_auto_hide_tabs_row_in_settings,
            ),
            (
                "settings-theme-hex",
                shoot_the_theme_editor_hex_field_in_settings,
            ),
            (
                "new-tab-insert",
                film_a_new_tab_opening_next_to_the_current_one,
            ),
            (
                "fold-after-new-tab",
                film_a_group_folding_right_after_a_new_tab,
            ),
            (
                "fold-holding-active",
                film_folding_a_group_holding_the_active_tab,
            ),
            (
                "unfold-holding-active",
                film_unfolding_a_group_holding_the_active_tab,
            ),
            (
                "fold-active-outside",
                film_folding_a_group_with_the_active_tab_outside,
            ),
            ("sidebar-close", film_the_sidebar_closing),
            ("hold-on-tab", film_holding_a_tab_on_another),
            (
                "drop-under-pinned-group",
                film_a_row_dropped_under_a_pinned_group,
            ),
            ("split-pane-reorder", film_a_split_pane_reordered),
            ("split-pane-drag-out", film_a_split_pane_dragged_out),
            ("tab-switcher-split", shoot_the_tab_switcher_over_a_split),
            ("split-top-apps", shoot_split_top_apps),
            ("pinned-folder-open", film_a_pinned_folder_opening),
            ("top-app-split", film_a_top_app_dragged_into_split_view),
            (
                "top-app-sidebar-split",
                film_a_top_app_held_on_a_sidebar_tab,
            ),
            ("nested-group", shoot_grouping_across_a_nested_group),
            (
                "selected-row-dark-green",
                shoot_the_selected_row_resting_and_lifted_in_dark_green,
            ),
        ];
        if let Ok(only) = std::env::var("ARDIA_SHOT_ONLY") {
            for &(name, film) in films {
                if only.split(',').any(|o| o == name) {
                    film();
                }
            }
            return;
        }
        shoot_a_hovered_strip_tab();
        shoot_the_bookmarks_bar_on_a_light_site_in_a_dark_window();
        for &(_, film) in films {
            film();
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
