#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    if std::env::args().any(|arg| arg == linux_host::UNREACHABLE_DISPLAY_CHILD) {
        linux_host::refuse_the_unreachable_display();
        return;
    }
    linux_host::run();
}

#[cfg(target_os = "linux")]
mod linux_host {
    use gpui::{
        AppContext as _, Bounds, ContentMask, Context, DispatchEventResult, FocusHandle,
        Focusable as _, HitboxId, Hsla, InteractiveElement as _, IntoElement, NativeView,
        NativeViewId, PaintNativeView, ParentElement as _, Platform, PlatformInput, PlatformWindow,
        Render, ScaledPixels, Scene, Styled as _, Window, WindowBounds, WindowHandle, WindowId,
        WindowKind, WindowOptions, WindowParams, div, point, px, size,
    };
    use gpui_platform::{ATTACHED_NEEDS_X11, FdInterest, HostLoop, HostWatch};
    use raw_window_handle::RawWindowHandle;
    use std::{
        cell::{Cell, RefCell},
        ffi::c_void,
        os::fd::RawFd,
        ptr::NonNull,
        rc::Rc,
        time::{Duration, Instant},
    };
    use x11rb::{
        connection::Connection,
        protocol::{
            Event,
            xproto::{self, ConnectionExt as _},
            xtest::ConnectionExt as _,
        },
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
    };

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    type Watch = (u64, RawFd, Rc<Cell<Option<Box<dyn FnMut()>>>>);
    type HostTask = Box<dyn FnOnce()>;

    #[derive(Default)]
    struct PollLoop {
        next_watch: Cell<u64>,
        watches: RefCell<Vec<Watch>>,
        tasks: RefCell<Vec<(Instant, HostTask)>>,
        quit_requested: Cell<bool>,
    }

    impl HostLoop for PollLoop {
        fn watch_fd(
            &self,
            fd: RawFd,
            interest: FdInterest,
            callback: Box<dyn FnMut()>,
        ) -> anyhow::Result<HostWatch> {
            anyhow::ensure!(
                interest == FdInterest::READABLE,
                "the test loop polls reads"
            );
            let id = self.next_watch.get() + 1;
            self.next_watch.set(id);
            self.watches
                .borrow_mut()
                .push((id, fd, Rc::new(Cell::new(Some(callback)))));
            Ok(HostWatch(id))
        }

        fn unwatch(&self, watch: HostWatch) {
            self.watches
                .borrow_mut()
                .retain(|(id, _, _)| *id != watch.0);
        }

        fn post_task(&self, delay: Duration, task: Box<dyn FnOnce()>) {
            self.tasks.borrow_mut().push((Instant::now() + delay, task));
        }

        fn request_quit(&self) {
            self.quit_requested.set(true);
        }
    }

    impl PollLoop {
        fn turn(&self, timeout: Duration) {
            let now = Instant::now();
            let due = {
                let mut tasks = self.tasks.borrow_mut();
                let (due, later): (Vec<_>, Vec<_>) =
                    tasks.drain(..).partition(|(at, _)| *at <= now);
                *tasks = later;
                due
            };
            for (_, task) in due {
                task();
            }
            let timeout = self
                .tasks
                .borrow()
                .iter()
                .map(|(at, _)| at.saturating_duration_since(Instant::now()))
                .min()
                .map_or(timeout, |next| next.min(timeout));
            let watches = self.watches.borrow().clone();
            let mut fds = watches
                .iter()
                .map(|(_, fd, _)| libc::pollfd {
                    fd: *fd,
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect::<Vec<_>>();
            let ready = unsafe {
                libc::poll(
                    fds.as_mut_ptr(),
                    fds.len() as libc::nfds_t,
                    timeout.as_millis() as libc::c_int,
                )
            };
            if ready <= 0 {
                return;
            }
            for (pollfd, (id, _, callback)) in fds.iter().zip(watches) {
                let still_watched = self
                    .watches
                    .borrow()
                    .iter()
                    .any(|(watched, _, _)| *watched == id);
                if pollfd.revents != 0
                    && still_watched
                    && let Some(mut running) = callback.take()
                {
                    running();
                    if callback.take().is_none() {
                        callback.set(Some(running));
                    }
                }
            }
        }

        fn pump_until(&self, mut done: impl FnMut() -> bool, what: &str) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                self.turn(Duration::from_millis(10));
            }
        }

        fn pump_for(&self, duration: Duration) {
            let until = Instant::now() + duration;
            self.pump_until(|| Instant::now() >= until, "a short pump");
        }
    }

    const PAGE: [f32; 4] = [100., 80., 400., 300.];
    const SLOT_INSET: f32 = 12.;

    struct PageSlot {
        sidebar: f32,
        page: NativeView,
        chrome: FocusHandle,
    }

    impl Render for PageSlot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_row()
                .child(
                    div()
                        .track_focus(&self.chrome)
                        .flex_none()
                        .w(px(self.sidebar))
                        .h_full(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .p(px(SLOT_INSET))
                        .child(self.page.clone()),
                )
        }
    }

    fn slot_rect(sidebar: f32, viewport: [f32; 2]) -> [f32; 4] {
        [
            sidebar + SLOT_INSET,
            SLOT_INSET,
            viewport[0] - sidebar - 2. * SLOT_INSET,
            viewport[1] - 2. * SLOT_INSET,
        ]
    }

    fn near(actual: [i32; 4], expected: [i32; 4]) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() <= 1)
    }

    fn a_page_slot_follows_layout_and_takes_focus() {
        let host = Rc::new(PollLoop::default());
        let application =
            gpui_platform::attached_linux_application(host.clone()).expect("an attached X11 app");
        let handle = application.run_embedded(|_| {});
        let (engine, _) = x11rb::connect(None).expect("a second X connection, as the engine");
        let page = create_page(&engine);
        let window = handle.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(800.), px(600.)),
                    ))),
                    ..WindowOptions::default()
                },
                |window, cx| {
                    let raw = NonNull::new(page as usize as *mut c_void).expect("a page window");
                    let page = unsafe { NativeView::new(raw, window, cx) }
                        .expect("X11 shows a child window as a native view");
                    let chrome = cx.focus_handle();
                    cx.new(|_| PageSlot {
                        sidebar: 200.,
                        page,
                        chrome,
                    })
                },
            )
            .expect("an attached app opens windows")
        });
        host.pump_until(|| is_viewable(&engine, page), "the slot to show its page");
        let container = parent_of(&engine, page);
        let xid = parent_of(&engine, container);
        let (scale, viewport) = handle.update(|cx| {
            window
                .update(cx, |_, window, _| {
                    let viewport = window.viewport_size();
                    (
                        window.scale_factor(),
                        [f32::from(viewport.width), f32::from(viewport.height)],
                    )
                })
                .expect("the window is open")
        });
        let placed = |sidebar: f32| {
            near(
                rect_in(&engine, page, xid),
                device(slot_rect(sidebar, viewport), scale),
            )
        };
        host.pump_until(|| placed(200.), "the page to sit in its slot");

        handle.update(|cx| {
            window
                .update(cx, |slot, _, cx| {
                    slot.sidebar = 280.;
                    cx.notify();
                })
                .expect("the window is open")
        });
        host.pump_until(|| placed(280.), "the page to follow its slot's new layout");

        let focused = |handle: &gpui::ApplicationHandle, page: bool| {
            handle.update(|cx| {
                window
                    .update(cx, |slot, window, cx| {
                        if page {
                            slot.page.focus_handle(cx).is_focused(window)
                        } else {
                            slot.chrome.is_focused(window)
                        }
                    })
                    .expect("the window is open")
            })
        };
        let rect = slot_rect(280., viewport);
        let inside = device([rect[0] + 40., rect[1] + 40., 0., 0.], scale);
        engine_events(&engine);
        click_at(&engine, xid, inside[0] as i16, inside[1] as i16);
        let mut page_pressed = false;
        host.pump_until(
            || {
                page_pressed |= engine_events(&engine)
                    .iter()
                    .any(|event| matches!(event, Event::ButtonPress(press) if press.event == page));
                page_pressed
            },
            "the page to hear a click on it",
        );
        engine
            .set_input_focus(xproto::InputFocus::PARENT, page, x11rb::CURRENT_TIME)
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || focused(&handle, true),
            "the page the engine focused on its click to be GPUI's focus",
        );

        let beside = device([40., 40., 0., 0.], scale);
        click_at(&engine, xid, beside[0] as i16, beside[1] as i16);
        host.pump_until(
            || focused(&handle, false),
            "a click on GPUI's chrome to focus it",
        );
        assert!(
            !focused(&handle, true),
            "the page loses focus to the chrome"
        );
        host.pump_for(Duration::from_millis(20));
        let focus = engine.get_input_focus().unwrap().reply().unwrap().focus;
        assert_eq!(focus, xid, "and keys go back to GPUI");

        handle.update(|cx| {
            window
                .update(cx, |_, window, _| window.remove_window())
                .expect("the window is open")
        });
        host.pump_for(Duration::from_millis(50));
        engine.sync().unwrap();
        assert!(
            engine.get_geometry(page).unwrap().reply().is_ok(),
            "closing the window keeps the page"
        );
        engine.destroy_window(page).unwrap();
        engine.sync().unwrap();
        drop(handle);
        host.pump_for(Duration::from_millis(20));
    }

    pub fn run() {
        let required = std::env::var_os("GPUI_ATTACHED_REQUIRE_DISPLAY").is_some();
        let display = std::env::var_os("DISPLAY").filter(|display| !display.is_empty());
        let Some(display) = display else {
            assert!(
                !required,
                "attached_linux needs an X server (run it under xvfb-run)"
            );
            eprintln!("attached_linux: skipped, DISPLAY is not set");
            return;
        };

        wayland_only_sessions_are_refused(&display);
        an_unreachable_x_server_is_refused();
        an_attached_application_runs_embedded();
        a_page_slot_follows_layout_and_takes_focus();

        let host = Rc::new(PollLoop::default());
        let platform: Rc<dyn Platform> =
            gpui_linux::attached_linux_platform(host.clone()).expect("an attached X11 platform");
        assert_eq!(
            host.watches.borrow().len(),
            1,
            "an attached platform watches its loop as soon as it exists"
        );
        let launched = Rc::new(Cell::new(false));
        platform.run(Box::new({
            let launched = launched.clone();
            move || launched.set(true)
        }));
        assert!(
            launched.get(),
            "run launches the app and returns to the host"
        );
        assert_eq!(
            host.watches.borrow().len(),
            1,
            "GPUI's loop is watched by the host"
        );

        foreground_tasks_run_from_the_host_loop(&host, &platform);
        let (engine, _) = x11rb::connect(None).expect("a second X connection, as the engine");
        let page = create_page(&engine);
        page_follows_the_scene_and_takes_routed_input(&host, &platform, &engine, page);
        page_survives_its_window(&host, &platform, &engine, page);
        if window_manager_runs(&engine) {
            assert!(
                !required,
                "the placement checks need an X server without a window manager (run it under xvfb-run)"
            );
            eprintln!(
                "attached_linux: placement checks skipped, a window manager places windows here"
            );
        } else {
            a_window_moved_and_resized_at_once_reports_where_it_is(&host, &platform, &engine);
            a_framed_window_reports_its_place_on_the_screen(&host, &platform, &engine);
            a_pointer_move_between_two_window_moves_lands_where_the_pointer_was(
                &host, &platform, &engine,
            );
        }
        quit_asks_the_host(&host, &platform);

        drop(platform);
        assert!(
            host.watches.borrow().is_empty(),
            "dropping the platform unwatches its loop"
        );
        eprintln!("attached_linux: all checks passed");
    }

    fn wayland_only_sessions_are_refused(display: &std::ffi::OsStr) {
        let wayland = std::env::var_os("WAYLAND_DISPLAY");
        unsafe {
            std::env::remove_var("DISPLAY");
            std::env::set_var("WAYLAND_DISPLAY", "wayland-test");
        }
        let error = gpui_linux::attached_linux_platform(Rc::new(PollLoop::default()))
            .err()
            .expect("attached mode refuses a session with neither X11 nor a host Wayland display");
        assert_eq!(error.to_string(), ATTACHED_NEEDS_X11, "{error:#}");
        unsafe {
            std::env::set_var("DISPLAY", display);
            match wayland {
                Some(wayland) => std::env::set_var("WAYLAND_DISPLAY", wayland),
                None => std::env::remove_var("WAYLAND_DISPLAY"),
            }
        }
    }

    pub const UNREACHABLE_DISPLAY_CHILD: &str = "--unreachable-display-child";

    pub fn refuse_the_unreachable_display() {
        let host = Rc::new(PollLoop::default());
        let refused = gpui_linux::attached_linux_platform(host.clone()).is_err();
        assert!(
            refused,
            "an X server that can't be reached fails construction"
        );
        assert!(
            host.watches.borrow().is_empty(),
            "and leaves no watch behind"
        );
    }

    fn an_unreachable_x_server_is_refused() {
        let status = std::process::Command::new(std::env::current_exe().expect("this test"))
            .arg(UNREACHABLE_DISPLAY_CHILD)
            .env("DISPLAY", "gpui-attached-unreachable.invalid:0")
            .env_remove("WAYLAND_DISPLAY")
            .status()
            .expect("the unreachable display check runs");
        assert!(status.success(), "the unreachable display check failed");
    }

    fn an_attached_application_runs_embedded() {
        let host = Rc::new(PollLoop::default());
        let application =
            gpui_platform::attached_linux_application(host.clone()).expect("an attached X11 app");
        let launched = Rc::new(Cell::new(false));
        let handle = application.run_embedded({
            let launched = launched.clone();
            move |cx| {
                launched.set(true);
                assert!(cx.windows().is_empty());
            }
        });
        assert!(
            launched.get(),
            "run_embedded launches and returns to the host"
        );
        let ran = Rc::new(Cell::new(false));
        handle.update(|cx| {
            let ran = ran.clone();
            cx.spawn(async move |_| ran.set(true)).detach();
        });
        host.pump_until(|| ran.get(), "an app task to run from the host's loop");
        handle.update(|cx| cx.quit());
        host.pump_until(
            || host.quit_requested.get(),
            "the app's quit to reach the host",
        );
    }

    fn foreground_tasks_run_from_the_host_loop(host: &PollLoop, platform: &Rc<dyn Platform>) {
        let ran = Rc::new(Cell::new(false));
        platform
            .foreground_executor()
            .spawn({
                let ran = ran.clone();
                async move { ran.set(true) }
            })
            .detach();
        host.pump_until(
            || ran.get(),
            "a foreground task to run from the host's loop",
        );
    }

    fn window_params() -> WindowParams {
        WindowParams {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))),
            titlebar: None,
            kind: WindowKind::Normal,
            is_movable: true,
            app_owns_titlebar_drag: false,
            is_resizable: true,
            is_minimizable: true,
            focus: true,
            show: true,
            icon: None,
            display_id: None,
            app_id: None,
            window_min_size: None,
            host_window: None,
        }
    }

    fn open_window(
        platform: &Rc<dyn Platform>,
        id: u64,
    ) -> (Box<dyn PlatformWindow>, xproto::Window) {
        let handle = WindowHandle::<Blank>::new(WindowId::from(id)).into();
        let mut window = platform
            .open_window(handle, window_params())
            .expect("an attached platform opens windows");
        window.map_window().expect("the window maps");
        let xid = match window.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Xcb(handle)) => handle.window.get(),
            Ok(RawWindowHandle::Xlib(handle)) => handle.window as u32,
            _ => panic!("an X11 window has an X window ID"),
        };
        (window, xid)
    }

    fn create_page(engine: &RustConnection) -> xproto::Window {
        let screen = &engine.setup().roots[0];
        let page = engine.generate_id().expect("a page ID");
        engine
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                page,
                screen.root,
                0,
                0,
                10,
                10,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &xproto::CreateWindowAux::new()
                    .background_pixel(screen.white_pixel)
                    .event_mask(
                        xproto::EventMask::BUTTON_PRESS
                            | xproto::EventMask::KEY_PRESS
                            | xproto::EventMask::FOCUS_CHANGE,
                    ),
            )
            .expect("a page window")
            .check()
            .expect("the page window exists");
        engine.flush().unwrap();
        page
    }

    fn scaled(rect: [f32; 4], scale: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(rect[0] * scale), ScaledPixels(rect[1] * scale)),
            size: size(ScaledPixels(rect[2] * scale), ScaledPixels(rect[3] * scale)),
        }
    }

    fn scene_with_page(id: NativeViewId, scale: f32) -> Scene {
        let mut scene = Scene::default();
        scene.insert_primitive(PaintNativeView::new(
            id,
            HitboxId::placeholder(),
            scaled(PAGE, scale),
            ContentMask {
                bounds: scaled([0., 0., 800., 600.], scale),
            },
            Hsla::default(),
        ));
        scene.finish();
        scene
    }

    fn parent_of(engine: &RustConnection, window: xproto::Window) -> xproto::Window {
        engine
            .query_tree(window)
            .unwrap()
            .reply()
            .expect("the window exists")
            .parent
    }

    fn is_viewable(engine: &RustConnection, window: xproto::Window) -> bool {
        engine
            .get_window_attributes(window)
            .unwrap()
            .reply()
            .is_ok_and(|attributes| attributes.map_state == xproto::MapState::VIEWABLE)
    }

    fn rect_in(
        engine: &RustConnection,
        window: xproto::Window,
        ancestor: xproto::Window,
    ) -> [i32; 4] {
        let geometry = engine.get_geometry(window).unwrap().reply().unwrap();
        let origin = engine
            .translate_coordinates(window, ancestor, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        [
            i32::from(origin.dst_x),
            i32::from(origin.dst_y),
            i32::from(geometry.width),
            i32::from(geometry.height),
        ]
    }

    fn child_at(engine: &RustConnection, window: xproto::Window, x: i16, y: i16) -> xproto::Window {
        engine
            .translate_coordinates(window, window, x, y)
            .unwrap()
            .reply()
            .unwrap()
            .child
    }

    fn device(rect: [f32; 4], scale: f32) -> [i32; 4] {
        rect.map(|value| (value * scale).round() as i32)
    }

    fn click_at(engine: &RustConnection, window: xproto::Window, x: i16, y: i16) {
        let screen_root = engine.setup().roots[0].root;
        let at = engine
            .translate_coordinates(window, screen_root, x, y)
            .unwrap()
            .reply()
            .unwrap();
        engine
            .xtest_fake_input(
                xproto::MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                screen_root,
                at.dst_x,
                at.dst_y,
                0,
            )
            .unwrap();
        engine
            .xtest_fake_input(
                xproto::BUTTON_PRESS_EVENT,
                1,
                x11rb::CURRENT_TIME,
                x11rb::NONE,
                0,
                0,
                0,
            )
            .unwrap();
        engine
            .xtest_fake_input(
                xproto::BUTTON_RELEASE_EVENT,
                1,
                x11rb::CURRENT_TIME,
                x11rb::NONE,
                0,
                0,
                0,
            )
            .unwrap();
        engine.sync().unwrap();
    }

    fn engine_events(engine: &RustConnection) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(event) = engine.poll_for_event().unwrap() {
            events.push(event);
        }
        events
    }

    fn page_follows_the_scene_and_takes_routed_input(
        host: &PollLoop,
        platform: &Rc<dyn Platform>,
        engine: &RustConnection,
        page: xproto::Window,
    ) {
        let (window, xid) = open_window(platform, 1);
        host.pump_until(|| is_viewable(engine, xid), "the GPUI window to map");
        let scale = window.scale_factor();
        let inputs = Rc::new(RefCell::new(Vec::<PlatformInput>::new()));
        window.on_input(Box::new({
            let inputs = inputs.clone();
            move |input| {
                inputs.borrow_mut().push(input);
                DispatchEventResult::default()
            }
        }));
        let page_id = NativeViewId::for_test(7);
        window.on_hit_test_native_view(Box::new(move |position| {
            let (x, y) = (f32::from(position.x), f32::from(position.y));
            (x >= PAGE[0] && y >= PAGE[1] && x < PAGE[0] + PAGE[2] && y < PAGE[1] + PAGE[3])
                .then_some(page_id)
        }));
        let active_changes = Rc::new(RefCell::new(Vec::new()));
        window.on_active_status_change(Box::new({
            let active_changes = active_changes.clone();
            move |active| active_changes.borrow_mut().push(active)
        }));
        let focused = Rc::new(RefCell::new(Vec::new()));
        window.on_native_view_focused(Box::new({
            let focused = focused.clone();
            move |id| focused.borrow_mut().push(id)
        }));

        let view = NonNull::new(page as usize as *mut c_void).unwrap();
        let attachment =
            unsafe { window.attach_native_view(page_id, view) }.expect("a child X window attaches");
        host.pump_for(Duration::from_millis(20));
        let container = parent_of(engine, page);
        assert_ne!(
            container,
            engine.setup().roots[0].root,
            "the page leaves the root"
        );
        assert_eq!(
            parent_of(engine, container),
            xid,
            "into a host inside the GPUI window"
        );
        assert!(!is_viewable(engine, page), "hidden until a scene paints it");
        assert!(
            unsafe { window.attach_native_view(NativeViewId::for_test(8), view) }.is_none(),
            "a page attaches once"
        );
        let missing = NonNull::new(0x7fff_fff0usize as *mut c_void).unwrap();
        assert!(
            unsafe { window.attach_native_view(NativeViewId::for_test(9), missing) }.is_none(),
            "a window that doesn't exist is refused"
        );

        window.draw(&scene_with_page(page_id, scale));
        host.pump_until(|| is_viewable(engine, page), "the page to show");
        assert_eq!(
            rect_in(engine, page, xid),
            device(PAGE, scale),
            "the page sits where the scene painted it"
        );
        let inside = device([150., 150., 0., 0.], scale);
        assert_eq!(
            child_at(engine, xid, inside[0] as i16, inside[1] as i16),
            container,
            "the X server routes the page's area to its host"
        );
        assert_eq!(
            child_at(engine, container, 50, 70),
            page,
            "and the host routes it to the page"
        );

        engine_events(engine);
        inputs.borrow_mut().clear();
        click_at(engine, xid, inside[0] as i16, inside[1] as i16);
        let mut page_pressed = false;
        host.pump_until(
            || {
                page_pressed |= engine_events(engine)
                    .iter()
                    .any(|event| matches!(event, Event::ButtonPress(press) if press.event == page));
                page_pressed
            },
            "the page to hear a click on it",
        );
        host.pump_for(Duration::from_millis(50));
        assert!(
            !inputs
                .borrow()
                .iter()
                .any(|input| matches!(input, PlatformInput::MouseDown(_))),
            "GPUI doesn't hear a click the page took"
        );

        let outside = device([20., 20., 0., 0.], scale);
        click_at(engine, xid, outside[0] as i16, outside[1] as i16);
        host.pump_until(
            || {
                inputs
                    .borrow()
                    .iter()
                    .any(|input| matches!(input, PlatformInput::MouseDown(_)))
            },
            "GPUI to hear a click beside the page",
        );
        assert!(
            !engine_events(engine)
                .iter()
                .any(|event| matches!(event, Event::ButtonPress(_))),
            "the page doesn't hear a click beside it"
        );

        window.set_focused_native_view(Some(page_id));
        host.pump_for(Duration::from_millis(20));
        let focus = engine.get_input_focus().unwrap().reply().unwrap().focus;
        assert_eq!(focus, page, "focusing the view focuses the page");
        window.set_focused_native_view(None);
        host.pump_for(Duration::from_millis(20));
        let focus = engine.get_input_focus().unwrap().reply().unwrap().focus;
        assert_eq!(focus, xid, "unfocusing the view gives keys back to GPUI");
        focused.borrow_mut().clear();
        active_changes.borrow_mut().clear();
        engine
            .set_input_focus(xproto::InputFocus::PARENT, page, x11rb::CURRENT_TIME)
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || !focused.borrow().is_empty(),
            "GPUI to hear the page took keyboard input",
        );
        assert_eq!(*focused.borrow(), [page_id]);
        assert!(
            !active_changes.borrow().contains(&false),
            "the window stays active while its page has focus"
        );

        window.draw(&Scene::default());
        host.pump_until(|| !is_viewable(engine, page), "the page to hide");

        drop(attachment);
        host.pump_for(Duration::from_millis(20));
        engine.sync().unwrap();
        assert_eq!(
            parent_of(engine, page),
            engine.setup().roots[0].root,
            "detaching gives the page back"
        );
        assert!(!is_viewable(engine, page), "hidden");
        assert!(
            engine.get_geometry(container).unwrap().reply().is_err(),
            "and destroys its host"
        );
        drop(window);
        host.pump_for(Duration::from_millis(50));
    }

    fn page_survives_its_window(
        host: &PollLoop,
        platform: &Rc<dyn Platform>,
        engine: &RustConnection,
        page: xproto::Window,
    ) {
        let (window, xid) = open_window(platform, 2);
        host.pump_until(|| is_viewable(engine, xid), "the GPUI window to map");
        let page_id = NativeViewId::for_test(1);
        let view = NonNull::new(page as usize as *mut c_void).unwrap();
        let attachment = unsafe { window.attach_native_view(page_id, view) }
            .expect("a page attaches again after detaching");
        window.draw(&scene_with_page(page_id, window.scale_factor()));
        drop(window);
        host.pump_for(Duration::from_millis(50));
        engine.sync().unwrap();
        assert!(
            engine.get_geometry(page).unwrap().reply().is_ok(),
            "closing a GPUI window never destroys an attached page"
        );
        assert_eq!(
            parent_of(engine, page),
            engine.setup().roots[0].root,
            "the page leaves with its window"
        );
        drop(attachment);
    }

    fn window_manager_runs(engine: &RustConnection) -> bool {
        let root = engine.setup().roots[0].root;
        let check = engine
            .intern_atom(true, b"_NET_SUPPORTING_WM_CHECK")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        let supporting = |window: xproto::Window| -> Option<xproto::Window> {
            engine
                .get_property(false, window, check, xproto::AtomEnum::WINDOW, 0, 1)
                .ok()?
                .reply()
                .ok()?
                .value32()?
                .next()
        };
        check != x11rb::NONE
            && supporting(root).is_some_and(|manager| supporting(manager) == Some(manager))
    }

    fn device_bounds(window: &dyn PlatformWindow) -> [i32; 4] {
        let bounds = window.bounds();
        device(
            [
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ],
            window.scale_factor(),
        )
    }

    fn place(engine: &RustConnection, window: xproto::Window, [x, y, width, height]: [i32; 4]) {
        engine
            .configure_window(
                window,
                &xproto::ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(width as u32)
                    .height(height as u32),
            )
            .unwrap();
        engine.sync().unwrap();
    }

    fn a_window_moved_and_resized_at_once_reports_where_it_is(
        host: &PollLoop,
        platform: &Rc<dyn Platform>,
        engine: &RustConnection,
    ) {
        let (window, xid) = open_window(platform, 3);
        host.pump_until(|| is_viewable(engine, xid), "the GPUI window to map");
        let tiled = [240, 160, 640, 480];
        assert_ne!(
            device_bounds(window.as_ref())[2..],
            tiled[2..],
            "the window opens at another size, so its new size shows the placement arrived"
        );
        place(engine, xid, tiled);
        host.pump_until(
            || device_bounds(window.as_ref())[2..] == tiled[2..],
            "the tiled size to reach the window",
        );
        assert_eq!(
            device_bounds(window.as_ref()),
            tiled,
            "a window moved and resized in one step, as a tiling window manager places it, reports its new place"
        );
        drop(window);
        host.pump_for(Duration::from_millis(20));
    }

    fn a_pointer_move_between_two_window_moves_lands_where_the_pointer_was(
        host: &PollLoop,
        platform: &Rc<dyn Platform>,
        engine: &RustConnection,
    ) {
        let (window, xid) = open_window(platform, 5);
        host.pump_until(|| is_viewable(engine, xid), "the GPUI window to map");
        let start = [100, 100, 400, 300];
        place(engine, xid, start);
        host.pump_until(
            || device_bounds(window.as_ref()) == start,
            "the window to settle where it was placed",
        );
        let window: Rc<dyn PlatformWindow> = Rc::from(window);
        let pointer_on_screen = Rc::new(RefCell::new(Vec::new()));
        let pressed_on_screen = Rc::new(RefCell::new(Vec::new()));
        let released_on_screen = Rc::new(RefCell::new(Vec::new()));
        window.on_input(Box::new({
            let window = Rc::downgrade(&window);
            let pointer_on_screen = pointer_on_screen.clone();
            let pressed_on_screen = pressed_on_screen.clone();
            let released_on_screen = released_on_screen.clone();
            move |input| {
                let (seen, position) = match &input {
                    PlatformInput::MouseMove(event) => (&pointer_on_screen, event.position),
                    PlatformInput::MouseDown(event) => (&pressed_on_screen, event.position),
                    PlatformInput::MouseUp(event) => (&released_on_screen, event.position),
                    _ => return DispatchEventResult::default(),
                };
                if let Some(window) = window.upgrade() {
                    let origin = window.bounds().origin;
                    let scale = window.scale_factor();
                    seen.borrow_mut().push([
                        ((f32::from(origin.x) + f32::from(position.x)) * scale).round() as i32,
                        ((f32::from(origin.y) + f32::from(position.y)) * scale).round() as i32,
                    ]);
                }
                DispatchEventResult::default()
            }
        }));
        let screen_root = engine.setup().roots[0].root;
        engine
            .xtest_fake_input(
                xproto::MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                screen_root,
                5,
                5,
                0,
            )
            .unwrap();
        engine.sync().unwrap();
        host.pump_for(Duration::from_millis(20));
        pointer_on_screen.borrow_mut().clear();
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(200))
            .unwrap();
        engine.sync().unwrap();
        engine
            .xtest_fake_input(
                xproto::MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                screen_root,
                317,
                213,
                0,
            )
            .unwrap();
        engine.sync().unwrap();
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(420))
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || !pointer_on_screen.borrow().is_empty(),
            "the queued pointer move to reach the window",
        );
        assert_eq!(
            pointer_on_screen.borrow()[0],
            [317, 213],
            "a pointer move queued between two window moves lands where the pointer was on the screen"
        );
        host.pump_until(
            || device_bounds(window.as_ref()) == [420, 100, 400, 300],
            "the second move to reach the window",
        );
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(150))
            .unwrap();
        engine.sync().unwrap();
        engine
            .xtest_fake_input(
                xproto::BUTTON_PRESS_EVENT,
                1,
                x11rb::CURRENT_TIME,
                x11rb::NONE,
                0,
                0,
                0,
            )
            .unwrap();
        engine.sync().unwrap();
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(380))
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || !pressed_on_screen.borrow().is_empty(),
            "the queued press to reach the window",
        );
        assert_eq!(
            pressed_on_screen.borrow()[0],
            [317, 213],
            "a press queued between two window moves lands where the pointer was on the screen"
        );
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(120))
            .unwrap();
        engine.sync().unwrap();
        engine
            .xtest_fake_input(
                xproto::BUTTON_RELEASE_EVENT,
                1,
                x11rb::CURRENT_TIME,
                x11rb::NONE,
                0,
                0,
                0,
            )
            .unwrap();
        engine.sync().unwrap();
        engine
            .configure_window(xid, &xproto::ConfigureWindowAux::new().x(400))
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || !released_on_screen.borrow().is_empty(),
            "the queued release to reach the window",
        );
        assert_eq!(
            released_on_screen.borrow()[0],
            [317, 213],
            "a release queued between two window moves lands where the pointer was on the screen"
        );
        drop(window);
        host.pump_for(Duration::from_millis(20));
    }

    fn a_framed_window_reports_its_place_on_the_screen(
        host: &PollLoop,
        platform: &Rc<dyn Platform>,
        engine: &RustConnection,
    ) {
        let (window, xid) = open_window(platform, 4);
        host.pump_until(|| is_viewable(engine, xid), "the GPUI window to map");
        let screen = &engine.setup().roots[0];
        let frame = engine.generate_id().unwrap();
        engine
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                frame,
                screen.root,
                300,
                200,
                700,
                520,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &xproto::CreateWindowAux::new(),
            )
            .unwrap();
        engine.map_window(frame).unwrap();
        engine.reparent_window(xid, frame, 6, 28).unwrap();
        engine.sync().unwrap();
        let framed = [6, 28, 680, 480];
        assert_ne!(
            device_bounds(window.as_ref())[2..],
            framed[2..],
            "the window opens at another size, so its new size shows the placement arrived"
        );
        place(engine, xid, framed);
        host.pump_until(
            || device_bounds(window.as_ref())[2..] == framed[2..],
            "the framed size to reach the window",
        );
        assert_eq!(
            device_bounds(window.as_ref()),
            [306, 228, 680, 480],
            "a window inside a window manager's frame reports where it is on the screen, not inside the frame"
        );
        engine
            .configure_window(frame, &xproto::ConfigureWindowAux::new().x(420).y(260))
            .unwrap();
        let regrown = [6, 28, 700, 500];
        place(engine, xid, regrown);
        host.pump_until(
            || device_bounds(window.as_ref())[2..] == regrown[2..],
            "the regrown size to reach the window",
        );
        assert_eq!(
            device_bounds(window.as_ref()),
            [426, 288, 700, 500],
            "a framed window resized after its frame moved reports the frame's new place"
        );
        engine
            .configure_window(frame, &xproto::ConfigureWindowAux::new().x(520).y(300))
            .unwrap();
        let moved_by_the_frame = xproto::ConfigureNotifyEvent {
            response_type: xproto::CONFIGURE_NOTIFY_EVENT,
            sequence: 0,
            event: xid,
            window: xid,
            above_sibling: x11rb::NONE,
            x: 526,
            y: 328,
            width: 700,
            height: 500,
            border_width: 0,
            override_redirect: false,
        };
        engine
            .send_event(
                false,
                xid,
                xproto::EventMask::STRUCTURE_NOTIFY,
                moved_by_the_frame,
            )
            .unwrap();
        engine.sync().unwrap();
        host.pump_until(
            || device_bounds(window.as_ref())[..2] == [526, 328],
            "the frame's move to reach the window",
        );
        assert_eq!(
            device_bounds(window.as_ref()),
            [526, 328, 700, 500],
            "a framed window moved with its frame reports the frame's new place"
        );
        drop(window);
        engine.destroy_window(frame).unwrap();
        engine.sync().unwrap();
        host.pump_for(Duration::from_millis(20));
    }

    fn quit_asks_the_host(host: &PollLoop, platform: &Rc<dyn Platform>) {
        let attempts = Rc::new(Cell::new(0));
        platform.on_quit(Box::new({
            let attempts = attempts.clone();
            move || {
                attempts.set(attempts.get() + 1);
                attempts.get() > 1
            }
        }));
        platform.quit();
        host.pump_until(|| host.quit_requested.get(), "quit to reach the host");
        assert_eq!(
            attempts.get(),
            2,
            "a shutdown that couldn't run is tried again before the host quits"
        );
    }
}
