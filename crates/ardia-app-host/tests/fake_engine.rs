#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn main() {
    eprintln!("fake_engine: the app library is hosted by the Linux and Windows engines only");
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn main() {
    fake::run();
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod fake {
    #[cfg(target_os = "windows")]
    use std::cell::RefCell;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use ardia_engine::abi::{AcEngineEvent, AcEngineReply};
    use ardia_engine::engine_api::*;
    use serde_json::{Value, json};

    #[derive(Clone, Debug)]
    struct HostCall {
        verb: String,
        args: Value,
        window: u64,
    }

    type Sink = (AcEngineEvent, usize);
    type Task = (Instant, EngineTaskFn, usize);
    type HeldReply = (AcEngineReply, usize);
    type RejectedSlot = (u64, String, [f64; 4]);

    static STOPPING: AtomicBool = AtomicBool::new(false);
    static STOPPED: AtomicBool = AtomicBool::new(false);
    static AFTER_STOP: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static CALLS: Mutex<Vec<HostCall>> = Mutex::new(Vec::new());
    static REJECT_SLOT_ONCE: Mutex<Option<RejectedSlot>> = Mutex::new(None);
    static ATTACHED: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());
    static DETACHED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    static TASKS: Mutex<Vec<Task>> = Mutex::new(Vec::new());
    static HELD_SERVICES: Mutex<Vec<HeldReply>> = Mutex::new(Vec::new());
    static SINK: Mutex<Option<Sink>> = Mutex::new(None);
    static ASK: Mutex<Option<(AskFn, usize)>> = Mutex::new(None);
    static ASKING: AtomicBool = AtomicBool::new(false);
    static DURING_ASK: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static NEXT_TAB: AtomicU64 = AtomicU64::new(100);
    static UI_THREAD: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
    static OFF_THREAD: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[cfg(target_os = "linux")]
    type Watch = (u64, i32, u32, FdReadyFn, usize);
    #[cfg(target_os = "linux")]
    static WATCHES: Mutex<Vec<Watch>> = Mutex::new(Vec::new());
    #[cfg(target_os = "linux")]
    static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);

    fn note(what: &str) {
        if ASKING.load(Ordering::Acquire) {
            DURING_ASK.lock().unwrap().push(what.to_owned());
        }
        if STOPPED.load(Ordering::Acquire) {
            AFTER_STOP.lock().unwrap().push(what.to_owned());
        }
        let here = std::thread::current().id();
        if UI_THREAD.lock().unwrap().is_some_and(|ui| ui != here) {
            OFF_THREAD.lock().unwrap().push(what.to_owned());
        }
    }

    fn text(pointer: *const c_char) -> String {
        if pointer.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }

    unsafe extern "C" fn set_event_sink(sink: Option<AcEngineEvent>, context: *mut c_void) {
        note("setEventSink");
        *SINK.lock().unwrap() = sink.map(|sink| (sink, context as usize));
    }

    unsafe extern "C" fn host_call(
        verb: *const c_char,
        args: *const c_char,
        window: u64,
        reply: AcEngineReply,
        context: *mut c_void,
    ) {
        let verb = text(verb);
        note(&format!("hostCall {verb}"));
        let args: Value = serde_json::from_str(&text(args)).unwrap_or(Value::Null);
        let call = HostCall {
            verb: verb.clone(),
            args,
            window,
        };
        let reject_slot = {
            let mut reject = REJECT_SLOT_ONCE.lock().unwrap();
            let matches = verb == "tab.show"
                && reject.as_ref().is_some_and(|(window, key, before)| {
                    visible_slot(&call, *window, key).is_some_and(|slot| {
                        slot[0] == before[0]
                            && slot[1] == before[1]
                            && slot[2] != before[2]
                            && slot[3] != before[3]
                    })
                });
            if matches {
                reject.take();
            }
            matches
        };
        CALLS.lock().unwrap().push(call);
        let answer = match verb.as_str() {
            "tab.show" if reject_slot => json!({ "error": "temporary placement failure" }),
            "tab.create" => json!({ "tab": NEXT_TAB.fetch_add(1, Ordering::Relaxed) }),
            "host.info" => json!({
                "chromium": "149.0.0.0",
                "chromiumVersion": "149.0.0.0",
                "launchArgs": ["fake_engine", "https://fake-engine.test/launched"],
            }),
            "tab.op" | "window.op" | "profile.op" | "engine.op" => {
                json!({ "error": "unsupported" })
            }
            _ => json!({ "ok": true }),
        };
        let answer = CString::new(answer.to_string()).unwrap();
        unsafe { reply(context, answer.as_ptr()) };
    }

    unsafe extern "C" fn engine_call(
        name: *const c_char,
        _profile: *const c_char,
        _args: *const c_char,
        reply: AcEngineReply,
        context: *mut c_void,
    ) {
        note(&format!("engineCall {}", text(name)));
        HELD_SERVICES
            .lock()
            .unwrap()
            .push((reply, context as usize));
    }

    unsafe extern "C" fn test_gate_refusal() -> *const c_char {
        std::ptr::null()
    }

    unsafe extern "C" fn post_task(delay: u64, task: EngineTaskFn, context: *mut c_void) -> i32 {
        if STOPPED.load(Ordering::Acquire) {
            AFTER_STOP.lock().unwrap().push("postTask".into());
        }
        if STOPPING.load(Ordering::Acquire) {
            return ARDIA_ENGINE_ERROR_STOPPING;
        }
        TASKS.lock().unwrap().push((
            Instant::now() + Duration::from_micros(delay),
            task,
            context as usize,
        ));
        ARDIA_ENGINE_OK
    }

    #[cfg(target_os = "linux")]
    unsafe extern "C" fn watch_fd(
        fd: i32,
        interest: u32,
        ready: FdReadyFn,
        context: *mut c_void,
    ) -> u64 {
        note("watchFd");
        let id = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
        WATCHES
            .lock()
            .unwrap()
            .push((id, fd, interest, ready, context as usize));
        id
    }

    #[cfg(target_os = "linux")]
    unsafe extern "C" fn unwatch_fd(watch: u64) {
        note("unwatchFd");
        WATCHES.lock().unwrap().retain(|(id, ..)| *id != watch);
    }

    #[cfg(target_os = "linux")]
    unsafe extern "C" fn display() -> *const ArdiaEngineDisplay {
        use std::sync::OnceLock;
        struct Shared(ArdiaEngineDisplay);
        unsafe impl Send for Shared {}
        unsafe impl Sync for Shared {}
        static DISPLAY: OnceLock<Shared> = OnceLock::new();
        static NAME: OnceLock<CString> = OnceLock::new();
        let name = NAME.get_or_init(|| {
            CString::new(std::env::var("DISPLAY").unwrap_or_default()).unwrap_or_default()
        });
        &DISPLAY
            .get_or_init(|| {
                Shared(ArdiaEngineDisplay {
                    size: std::mem::size_of::<ArdiaEngineDisplay>() as u32,
                    kind: ARDIA_ENGINE_SURFACE_X11,
                    name: name.as_ptr(),
                    native_display: std::ptr::null_mut(),
                })
            })
            .0
    }

    unsafe extern "C" fn attach_window(surface: *const ArdiaEngineWindowSurface) -> i32 {
        note("attachWindow");
        if surface.is_null() {
            return ARDIA_ENGINE_ERROR_BAD_ARGUMENT;
        }
        let surface = unsafe { *surface };
        ATTACHED
            .lock()
            .unwrap()
            .push((surface.kind, surface.window_handle));
        ARDIA_ENGINE_OK
    }

    unsafe extern "C" fn detach_window(window: u64) {
        note("detachWindow");
        DETACHED.lock().unwrap().push(window);
    }

    unsafe extern "C" fn set_question_handler(ask: Option<AskFn>, context: *mut c_void) {
        note("setQuestionHandler");
        *ASK.lock().unwrap() = ask.map(|ask| (ask, context as usize));
    }

    unsafe extern "C" fn take_answer(answers: *mut c_void, json: *const c_char) {
        let answers = unsafe { &mut *answers.cast::<Vec<Value>>() };
        answers.push(serde_json::from_str(&text(json)).unwrap_or(Value::Null));
    }

    fn ask(question: Value) -> Option<Value> {
        let (ask, context) = ASK
            .lock()
            .unwrap()
            .expect("the app installed its question handler");
        let question = CString::new(question.to_string()).unwrap();
        let mut answers: Vec<Value> = Vec::new();
        ASKING.store(true, Ordering::Release);
        unsafe {
            ask(
                context as *mut c_void,
                question.as_ptr(),
                take_answer,
                (&raw mut answers).cast(),
            )
        };
        ASKING.store(false, Ordering::Release);
        assert!(answers.len() <= 1, "a question got {answers:?}");
        answers.pop()
    }

    unsafe extern "C" fn set_display_dispatch(
        _dispatch: Option<EngineTaskFn>,
        _context: *mut c_void,
    ) {
        note("setDisplayDispatch");
    }

    fn table() -> &'static ArdiaEngineApi {
        Box::leak(Box::new(ArdiaEngineApi {
            version: ARDIA_ENGINE_API_VERSION,
            size: std::mem::size_of::<ArdiaEngineApi>() as u32,
            set_event_sink: Some(set_event_sink),
            host_call: Some(host_call),
            engine_call: Some(engine_call),
            test_gate_refusal: Some(test_gate_refusal),
            post_task: Some(post_task),
            #[cfg(target_os = "linux")]
            watch_fd: Some(watch_fd),
            #[cfg(not(target_os = "linux"))]
            watch_fd: None,
            #[cfg(target_os = "linux")]
            unwatch_fd: Some(unwatch_fd),
            #[cfg(not(target_os = "linux"))]
            unwatch_fd: None,
            #[cfg(target_os = "linux")]
            display: Some(display),
            #[cfg(not(target_os = "linux"))]
            display: None,
            attach_window: Some(attach_window),
            detach_window: Some(detach_window),
            set_question_handler: Some(set_question_handler),
            set_display_dispatch: Some(set_display_dispatch),
        }))
    }

    fn library_path() -> PathBuf {
        let (prefix, suffix) = if cfg!(windows) {
            ("ardia_app_host", ".dll")
        } else {
            ("libardia_app_host", ".so")
        };
        let exe = std::env::current_exe().expect("the harness knows where it is");
        let mut folders = Vec::new();
        for dir in exe.ancestors().skip(1) {
            folders.push(dir.to_path_buf());
            folders.push(dir.join("deps"));
            if let Ok(builds) = std::fs::read_dir(dir.join("build").join("ardia-app-host")) {
                folders.extend(builds.flatten().map(|build| build.path().join("out")));
            }
        }
        folders
            .iter()
            .filter_map(|folder| std::fs::read_dir(folder).ok())
            .flat_map(|entries| entries.flatten())
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(prefix) && name.ends_with(suffix)
            })
            .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
            .max_by_key(|(modified, _)| *modified)
            .map(|(_, path)| path)
            .unwrap_or_else(|| {
                panic!(
                    "the app library {prefix}*{suffix} wasn't built near {}",
                    exe.display()
                )
            })
    }

    fn run_due_tasks() {
        let now = Instant::now();
        let due: Vec<Task> = {
            let mut tasks = TASKS.lock().unwrap();
            let (due, later): (Vec<Task>, Vec<Task>) =
                tasks.drain(..).partition(|(at, ..)| *at <= now);
            *tasks = later;
            due
        };
        for (_, task, context) in due {
            unsafe { task(context as *mut c_void) };
        }
    }

    #[cfg(target_os = "linux")]
    fn turn() {
        run_due_tasks();
        let watches: Vec<Watch> = WATCHES.lock().unwrap().clone();
        let mut fds: Vec<libc::pollfd> = watches
            .iter()
            .map(|(_, fd, interest, ..)| libc::pollfd {
                fd: *fd,
                events: if interest & ARDIA_ENGINE_FD_WRITABLE != 0 {
                    libc::POLLIN | libc::POLLOUT
                } else {
                    libc::POLLIN
                },
                revents: 0,
            })
            .collect();
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 5) };
        if ready <= 0 {
            return;
        }
        for (pollfd, (id, fd, _, callback, context)) in fds.iter().zip(watches) {
            let live = WATCHES.lock().unwrap().iter().any(|(w, ..)| *w == id);
            if pollfd.revents != 0 && live {
                let mut conditions = 0;
                if pollfd.revents & libc::POLLIN != 0 {
                    conditions |= ARDIA_ENGINE_FD_READABLE;
                }
                if pollfd.revents & libc::POLLOUT != 0 {
                    conditions |= ARDIA_ENGINE_FD_WRITABLE;
                }
                unsafe { callback(context as *mut c_void, fd, conditions) };
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn turn() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        run_due_tasks();
        let pre_translate = PRE_TRANSLATE.with(|slot| *slot.borrow());
        let mut message: MSG = unsafe { std::mem::zeroed() };
        let mut handled = 0;
        while handled < 64
            && unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0
        {
            handled += 1;
            let consumed =
                pre_translate.is_some_and(|pre| unsafe { pre((&raw const message).cast()) } != 0);
            if !consumed {
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        if handled == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(target_os = "windows")]
    thread_local! {
        static PRE_TRANSLATE: RefCell<Option<ArdiaAppPreTranslateMessageFn>> = const { RefCell::new(None) };
    }

    #[cfg(target_os = "windows")]
    fn resize_natively(window: u64, width: u32, height: u32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
        };
        let resized = unsafe {
            SetWindowPos(
                window as usize as _,
                std::ptr::null_mut(),
                0,
                0,
                width as i32,
                height as i32,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
            )
        };
        assert_ne!(resized, 0);
    }

    #[cfg(target_os = "linux")]
    fn resize_natively(window: u64, width: u32, height: u32) {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt};
        let (connection, _) = x11rb::connect(None).expect("an X connection for the resize");
        connection
            .configure_window(
                window.try_into().unwrap(),
                &ConfigureWindowAux::new().width(width).height(height),
            )
            .expect("send the resize")
            .check()
            .expect("resize succeeded");
        connection.flush().expect("flush the resize");
    }

    #[cfg(target_os = "windows")]
    fn client_size(window: u64) -> [f64; 2] {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        let mut rect = RECT::default();
        assert_ne!(unsafe { GetClientRect(window as usize as _, &mut rect) }, 0);
        [
            f64::from(rect.right - rect.left),
            f64::from(rect.bottom - rect.top),
        ]
    }

    #[cfg(target_os = "linux")]
    fn client_size(window: u64) -> [f64; 2] {
        use x11rb::protocol::xproto::ConnectionExt;
        let (connection, _) = x11rb::connect(None).expect("an X connection for the client size");
        let geometry = connection
            .get_geometry(window.try_into().unwrap())
            .expect("request the client size")
            .reply()
            .expect("read the client size");
        [f64::from(geometry.width), f64::from(geometry.height)]
    }

    #[cfg(target_os = "windows")]
    fn close_natively(window: u64) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        let posted = unsafe { PostMessageW(window as usize as _, WM_CLOSE, 0, 0) };
        assert_ne!(posted, 0, "WM_CLOSE reached the window");
    }

    #[cfg(target_os = "linux")]
    fn close_natively(window: u64) {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};
        let (connection, _) = x11rb::connect(None).expect("an X connection for the close");
        let atom = |name: &[u8]| {
            connection
                .intern_atom(false, name)
                .expect("intern")
                .reply()
                .expect("an atom")
                .atom
        };
        let protocols = atom(b"WM_PROTOCOLS");
        let delete = atom(b"WM_DELETE_WINDOW");
        let window = u32::try_from(window).expect("an XID fits 32 bits");
        let event = ClientMessageEvent::new(32, window, protocols, [delete, 0, 0, 0, 0]);
        connection
            .send_event(false, window, EventMask::NO_EVENT, event)
            .expect("send the close")
            .check()
            .expect("the close was sent");
        connection.flush().expect("flush the close");
    }

    #[cfg(target_os = "windows")]
    unsafe fn load_like_the_engine(
        path: &std::path::Path,
    ) -> Result<libloading::Library, libloading::Error> {
        use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library};
        unsafe { Library::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map(Into::into)
    }

    #[cfg(target_os = "windows")]
    fn unresolved_imports(path: &std::path::Path) -> String {
        let Ok(image) = std::fs::read(path) else {
            return String::new();
        };
        let u16_at = |at: usize| {
            image
                .get(at..at + 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
        };
        let u32_at = |at: usize| {
            image
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let u64_at = |at: usize| {
            image
                .get(at..at + 8)
                .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        };
        let text_at = |at: usize| {
            image.get(at..).map(|rest| {
                let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                String::from_utf8_lossy(&rest[..end]).into_owned()
            })
        };
        let Some(nt) = u32_at(0x3c).map(|v| v as usize) else {
            return String::new();
        };
        let (Some(sections), Some(optional_size)) = (u16_at(nt + 6), u16_at(nt + 20)) else {
            return String::new();
        };
        let optional = nt + 24;
        let Some(import_rva) = u32_at(optional + 112 + 8) else {
            return String::new();
        };
        let table = optional + optional_size as usize;
        let offset_of = |rva: u32| {
            (0..sections as usize).find_map(|index| {
                let header = table + index * 40;
                let virtual_size = u32_at(header + 8)?;
                let virtual_address = u32_at(header + 12)?;
                let raw = u32_at(header + 20)?;
                (rva >= virtual_address && rva < virtual_address + virtual_size.max(1))
                    .then(|| (rva - virtual_address + raw) as usize)
            })
        };
        let mut missing = Vec::new();
        let Some(mut descriptor) = offset_of(import_rva) else {
            return String::new();
        };
        while let (Some(lookup), Some(name_rva)) = (u32_at(descriptor), u32_at(descriptor + 12)) {
            if name_rva == 0 {
                break;
            }
            let dll = offset_of(name_rva).and_then(text_at).unwrap_or_default();
            let library = unsafe { libloading::Library::new(&dll) };
            let mut thunk = offset_of(if lookup != 0 {
                lookup
            } else {
                u32_at(descriptor + 16).unwrap_or(0)
            });
            while let Some(at) = thunk {
                let Some(entry) = u64_at(at).filter(|entry| *entry != 0) else {
                    break;
                };
                if entry & (1 << 63) == 0
                    && let Some(name) = offset_of(entry as u32).and_then(|at| text_at(at + 2))
                {
                    let found = library.as_ref().is_ok_and(|library| {
                        let mut symbol = name.clone().into_bytes();
                        symbol.push(0);
                        unsafe { library.get::<*const ()>(&symbol) }.is_ok()
                    });
                    if !found {
                        missing.push(format!("{dll}!{name}"));
                    }
                }
                thunk = Some(at + 8);
            }
            descriptor += 20;
        }
        if missing.is_empty() {
            String::new()
        } else {
            format!("; imports this system lacks: {}", missing.join(", "))
        }
    }

    #[cfg(target_os = "linux")]
    fn unresolved_imports(_: &std::path::Path) -> String {
        String::new()
    }

    #[cfg(target_os = "linux")]
    unsafe fn load_like_the_engine(
        path: &std::path::Path,
    ) -> Result<libloading::Library, libloading::Error> {
        use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
        unsafe { Library::open(Some(path), RTLD_NOW | RTLD_LOCAL) }.map(Into::into)
    }

    fn pump_until(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; host calls so far: {:?}",
                CALLS
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|call| format!("{} {} @{}", call.verb, call.args, call.window))
                    .collect::<Vec<_>>()
            );
            turn();
        }
    }

    fn send_event(topic: &str, payload: Value) {
        let sink = *SINK.lock().unwrap();
        let (sink, context) = sink.expect("the app installed its event sink");
        let topic = CString::new(topic).unwrap();
        let payload = CString::new(payload.to_string()).unwrap();
        unsafe { sink(context as *mut c_void, topic.as_ptr(), payload.as_ptr()) };
    }

    fn visible_slot(call: &HostCall, window: u64, key: &str) -> Option<[f64; 4]> {
        if call.window != window
            || call.args["key"] != key
            || call.args["unit"] != "px"
            || call.args["visible"] != true
        {
            return None;
        }
        Some([
            call.args["x"].as_f64()?,
            call.args["y"].as_f64()?,
            call.args["width"].as_f64()?,
            call.args["height"].as_f64()?,
        ])
    }

    fn calls(verb: &str) -> Vec<HostCall> {
        CALLS
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.verb == verb)
            .cloned()
            .collect()
    }

    pub fn run() {
        if cfg!(target_os = "linux")
            && std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty())
        {
            assert!(
                std::env::var_os("GPUI_ATTACHED_REQUIRE_DISPLAY").is_none(),
                "fake_engine needs an X server (run it under xvfb-run)"
            );
            eprintln!("fake_engine: skipped, DISPLAY is not set");
            return;
        }
        let data = tempfile::tempdir().expect("a scratch data folder");
        unsafe {
            std::env::set_var("ARDIA_DATA_DIR", data.path());
            std::env::set_var("ARDIA_BACKGROUND", "1");
        }
        *UI_THREAD.lock().unwrap() = Some(std::thread::current().id());
        let path = library_path();
        let library = unsafe { load_like_the_engine(&path) }.unwrap_or_else(|e| {
            panic!(
                "{} didn't load: {e:?}{}",
                path.display(),
                unresolved_imports(&path)
            )
        });
        let abi: ArdiaAppAbiVersionFn = *unsafe { library.get(b"ArdiaAppAbiVersion\0") }.unwrap();
        let start: ArdiaAppStartFn = *unsafe { library.get(b"ArdiaAppStart\0") }.unwrap();
        let stop: ArdiaAppStopFn = *unsafe { library.get(b"ArdiaAppStop\0") }.unwrap();
        let failure: ArdiaAppStartFailureTextFn =
            *unsafe { library.get(b"ArdiaAppStartFailureText\0") }.unwrap();
        #[cfg(target_os = "windows")]
        {
            let pre: ArdiaAppPreTranslateMessageFn =
                *unsafe { library.get(b"ArdiaAppPreTranslateMessage\0") }.unwrap();
            assert_eq!(
                unsafe { pre(std::ptr::null()) },
                0,
                "a null message is never consumed"
            );
            PRE_TRANSLATE.with(|slot| *slot.borrow_mut() = Some(pre));
        }
        #[cfg(target_os = "linux")]
        {
            assert!(
                unsafe {
                    library.get::<ArdiaAppPreTranslateMessageFn>(b"ArdiaAppPreTranslateMessage\0")
                }
                .is_err(),
                "pre-translate is a Windows export"
            );
        }

        assert_eq!(unsafe { abi() }, ARDIA_APP_ABI_VERSION);
        let table = table();
        let started = unsafe { start(table) };
        assert_eq!(
            started,
            ARDIA_APP_START_OK,
            "the app refused to start: {}",
            text(unsafe { failure() })
        );
        eprintln!("fake_engine: started");

        pump_until("a window to attach", 60, || {
            !ATTACHED.lock().unwrap().is_empty()
        });
        let (kind, handle) = ATTACHED.lock().unwrap()[0];
        let expected_kind = if cfg!(windows) {
            ARDIA_ENGINE_SURFACE_WIN32
        } else {
            ARDIA_ENGINE_SURFACE_X11
        };
        assert_eq!(kind, expected_kind, "the surface names the window system");
        assert_ne!(handle, 0, "the surface names a real window");
        eprintln!("fake_engine: window {handle} attached");

        pump_until("tab.create for the engine's launch arguments", 30, || {
            calls("tab.create").iter().any(|call| {
                call.args.get("url").and_then(Value::as_str)
                    == Some("https://fake-engine.test/launched")
            })
        });
        pump_until("the event sink", 10, || SINK.lock().unwrap().is_some());
        send_event(
            "bridge",
            json!({ "event": "openUrls", "urls": ["https://fake-engine.test/"] }),
        );
        pump_until("tab.create from the bridge event", 30, || {
            calls("tab.create").iter().any(|call| {
                call.args.get("url").and_then(Value::as_str) == Some("https://fake-engine.test/")
            })
        });
        let created = calls("tab.create")
            .into_iter()
            .find(|call| {
                call.args.get("url").and_then(Value::as_str) == Some("https://fake-engine.test/")
            })
            .unwrap();
        let attached = |window: u64| {
            ATTACHED
                .lock()
                .unwrap()
                .iter()
                .any(|(_, handle)| *handle == window)
        };
        assert!(
            attached(created.window),
            "tab.create goes out in an attached GPUI window, not {}",
            created.window
        );
        let tab_window = created.window;
        let key = created.args["key"]
            .as_str()
            .expect("tab.create names its key")
            .to_owned();
        eprintln!("fake_engine: tab.create {key} in {tab_window}");

        pump_until("tab.show for the opened tab", 30, || {
            calls("tab.show")
                .iter()
                .any(|call| visible_slot(call, tab_window, &key).is_some())
        });
        let settled = Instant::now() + Duration::from_millis(200);
        pump_until("the initial layout to settle", 5, || {
            Instant::now() >= settled
        });
        let history = calls("tab.show");
        let [x, y, width, height] = history
            .iter()
            .rev()
            .find_map(|call| visible_slot(call, tab_window, &key))
            .expect("the tab was shown with a physical frame in its GPUI window");
        assert!(width > 0.0 && height > 0.0);
        assert!(x > 0.0 || y > 0.0);
        let [before_width, before_height] = client_size(tab_window);
        assert!(width < before_width && height < before_height);
        assert!(x + width <= before_width && y + height <= before_height);
        *REJECT_SLOT_ONCE.lock().unwrap() = Some((tab_window, key.clone(), [x, y, width, height]));
        resize_natively(tab_window, 937, 657);
        let mut after_size = [before_width, before_height];
        pump_until("the resized client bounds to apply", 15, || {
            after_size = client_size(tab_window);
            after_size[0] != before_width && after_size[1] != before_height
        });
        let [after_width, after_height] = after_size;
        let expected = [
            x,
            y,
            width + (after_width - before_width),
            height + (after_height - before_height),
        ];
        pump_until("tab.show retries the exact resized web slot", 15, || {
            calls("tab.show")[history.len()..]
                .iter()
                .filter(|call| visible_slot(call, tab_window, &key) == Some(expected))
                .count()
                >= 2
        });
        assert!(REJECT_SLOT_ONCE.lock().unwrap().is_none());
        eprintln!("fake_engine: tab.show {key} in {tab_window}");

        let menu = |tab: &str| {
            ask(
                json!({ "question": "contextMenuItems", "tab": tab, "on": "selection", "value": "fake" }),
            )
        };
        assert_eq!(
            menu(&key).and_then(|items| items[0]["id"].as_str().map(str::to_owned)),
            Some("search".to_owned()),
            "a question naming the tab's key reaches the app's policy"
        );
        assert_eq!(
            menu("t-unknown"),
            None,
            "an unknown key gets the engine's default"
        );
        let key_a = |window: String| {
            ask(
                json!({ "question": "handleKey", "window": window, "event": {
                "kind": "down", "keyCode": 0, "characters": "a", "charactersIgnoringModifiers": "a",
                "modifiers": 0, "isRepeat": false
            } }),
            )
        };
        assert_eq!(
            key_a(tab_window.to_string()),
            Some(json!(false)),
            "a question naming a hosted window's handle reaches the app's policy"
        );
        assert_eq!(
            key_a("1".into()),
            None,
            "a window handle the app doesn't host gets the engine's default"
        );
        let shortcut = |tab: Option<&str>| {
            let mut question = json!({ "question": "extensionActionShortcut", "payload": {} });
            if let Some(tab) = tab {
                question["tab"] = json!(tab);
            }
            ask(question)
        };
        assert_eq!(
            shortcut(None),
            Some(json!(false)),
            "a question without a tab still reaches the app's policy"
        );
        assert_eq!(
            shortcut(Some("t-unknown")),
            None,
            "a question naming an unknown tab gets the engine's default"
        );
        ask(json!({ "question": "runContextMenu", "tab": key, "menu": { "items": [] } }));
        assert_eq!(
            DURING_ASK.lock().unwrap().clone(),
            Vec::<String>::new(),
            "the app called the engine while answering a question"
        );
        assert_eq!(
            ask(json!({ "question": "holdsTerminate" })),
            None,
            "holdsTerminate stays with the quit flow"
        );
        eprintln!("fake_engine: questions answered by the app's policy");

        send_event(
            "tab",
            json!({ "key": key, "name": "navigation", "data": {
                "url": "https://fake-engine.test/", "title": "Fake engine", "isLoading": false,
                "canGoBack": false, "canGoForward": false, "committedUrl": "https://fake-engine.test/"
            } }),
        );
        let settle = Instant::now() + Duration::from_millis(500);
        pump_until("a quiet moment", 5, || Instant::now() >= settle);

        let windows: Vec<u64> = ATTACHED
            .lock()
            .unwrap()
            .iter()
            .map(|(_, handle)| *handle)
            .collect();
        for window in &windows {
            close_natively(*window);
        }
        pump_until("every closed window to detach", 30, || {
            let detached = DETACHED.lock().unwrap();
            windows.iter().all(|window| detached.contains(window))
        });
        let after_close = Instant::now() + Duration::from_secs(1);
        pump_until("a moment after the last window closed", 5, || {
            Instant::now() >= after_close
        });
        assert!(
            calls("app.quit").is_empty(),
            "closing the last window quit the app instead of leaving the quit to the engine"
        );
        eprintln!("fake_engine: the last window closed and the app kept running");

        let again = unsafe { start(table) };
        assert_ne!(again, ARDIA_APP_START_OK, "a second start is refused");
        assert!(
            !text(unsafe { failure() }).is_empty(),
            "a refused start says why"
        );

        let stopping = Instant::now();
        STOPPING.store(true, Ordering::Release);
        TASKS.lock().unwrap().clear();
        unsafe { stop() };
        STOPPED.store(true, Ordering::Release);
        assert!(
            stopping.elapsed() < Duration::from_secs(15),
            "stop returned promptly"
        );
        assert!(
            SINK.lock().unwrap().is_none(),
            "stop removes the event sink"
        );
        assert!(
            ASK.lock().unwrap().is_none(),
            "stop removes the question handler"
        );
        let held = std::mem::take(&mut *HELD_SERVICES.lock().unwrap());
        eprintln!(
            "fake_engine: stopped with {} unanswered engine calls dropped",
            held.len()
        );
        drop(held);
        TASKS.lock().unwrap().clear();
        #[cfg(target_os = "linux")]
        assert!(
            WATCHES.lock().unwrap().is_empty(),
            "stop unwatches every fd"
        );
        let quiet = Instant::now() + Duration::from_millis(300);
        while Instant::now() < quiet {
            turn();
        }
        let late = AFTER_STOP.lock().unwrap().clone();
        assert!(
            late.is_empty(),
            "the app called the engine after it stopped: {late:?}"
        );
        let off = OFF_THREAD.lock().unwrap().clone();
        assert!(
            off.is_empty(),
            "the app called the engine off its UI thread: {off:?}"
        );
        std::mem::forget(library);
        std::mem::forget(data);
        eprintln!("fake_engine: all checks passed");
    }
}
