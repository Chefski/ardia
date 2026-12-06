use std::ffi::{c_char, c_void};
use std::mem::{offset_of, size_of};

use crate::abi::{AcEngineDispatch, AcEngineReply, AcEngineSetEventSink};
use crate::error::{EngineError, EngineResult};

pub const ARDIA_ENGINE_API_VERSION: u32 = 2;
pub const ARDIA_ENGINE_API_MIN_VERSION: u32 = 1;
pub const ARDIA_ENGINE_API_V1_SIZE: usize = offset_of!(ArdiaEngineApi, post_task);
pub const ARDIA_APP_ABI_VERSION: u32 = 2;

pub const ARDIA_ENGINE_OK: i32 = 0;
pub const ARDIA_ENGINE_ERROR_UNSUPPORTED: i32 = 1;
pub const ARDIA_ENGINE_ERROR_BAD_ARGUMENT: i32 = 2;
pub const ARDIA_ENGINE_ERROR_WRONG_THREAD: i32 = 3;
pub const ARDIA_ENGINE_ERROR_STOPPING: i32 = 4;

pub const ARDIA_ENGINE_FD_READABLE: u32 = 0x1;
pub const ARDIA_ENGINE_FD_WRITABLE: u32 = 0x2;

pub const ARDIA_ENGINE_SURFACE_NONE: u32 = 0;
pub const ARDIA_ENGINE_SURFACE_WIN32: u32 = 1;
pub const ARDIA_ENGINE_SURFACE_X11: u32 = 2;
pub const ARDIA_ENGINE_SURFACE_WAYLAND: u32 = 3;

pub const ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE: u32 = 32;

pub const ARDIA_APP_START_OK: i32 = 0;

pub const ARDIA_APP_ABI_VERSION_SYMBOL: &str = "ArdiaAppAbiVersion";
pub const ARDIA_APP_START_SYMBOL: &str = "ArdiaAppStart";
pub const ARDIA_APP_PRE_TRANSLATE_MESSAGE_SYMBOL: &str = "ArdiaAppPreTranslateMessage";
pub const ARDIA_APP_STOP_SYMBOL: &str = "ArdiaAppStop";
pub const ARDIA_APP_START_FAILURE_SYMBOL: &str = "ArdiaAppStartFailure";
pub const ARDIA_APP_START_FAILURE_TEXT_SYMBOL: &str = "ArdiaAppStartFailureText";

#[cfg(windows)]
pub const ARDIA_APP_LIBRARY_NAME: &str = "ArdiaApp.dll";
#[cfg(not(windows))]
pub const ARDIA_APP_LIBRARY_NAME: &str = "libardia_app.so";

pub const UNSUPPORTED_REPLY: &str = "unsupported";
pub const LEGACY_UNSUPPORTED_REPLIES: [&str; 3] = [
    "unknown verb",
    "unknown method",
    "the ardia command is not on Windows yet",
];

pub fn is_unsupported_reply(message: &str) -> bool {
    message == UNSUPPORTED_REPLY || LEGACY_UNSUPPORTED_REPLIES.contains(&message)
}

pub type HostCallFn = unsafe extern "C" fn(
    verb: *const c_char,
    args_json: *const c_char,
    window_handle: u64,
    reply: AcEngineReply,
    context: *mut c_void,
);
pub type SetSinkFn = AcEngineSetEventSink;
pub type TestGateFn = unsafe extern "C" fn() -> *const c_char;
pub type EngineTaskFn = unsafe extern "C" fn(context: *mut c_void);
pub type FdReadyFn = unsafe extern "C" fn(context: *mut c_void, fd: i32, ready: u32);
pub type AskFn = unsafe extern "C" fn(
    context: *mut c_void,
    question_json: *const c_char,
    answer: AcEngineReply,
    answer_context: *mut c_void,
);
pub type PostTaskFn =
    unsafe extern "C" fn(delay_microseconds: u64, task: EngineTaskFn, context: *mut c_void) -> i32;
pub type WatchFdFn =
    unsafe extern "C" fn(fd: i32, interest: u32, ready: FdReadyFn, context: *mut c_void) -> u64;
pub type UnwatchFdFn = unsafe extern "C" fn(watch: u64);
pub type DisplayFn = unsafe extern "C" fn() -> *const ArdiaEngineDisplay;
pub type AttachWindowFn = unsafe extern "C" fn(surface: *const ArdiaEngineWindowSurface) -> i32;
pub type DetachWindowFn = unsafe extern "C" fn(window_handle: u64);
pub type SetQuestionHandlerFn = unsafe extern "C" fn(ask: Option<AskFn>, context: *mut c_void);
pub type SetDisplayDispatchFn =
    unsafe extern "C" fn(dispatch: Option<EngineTaskFn>, context: *mut c_void);

pub type ArdiaAppAbiVersionFn = unsafe extern "C" fn() -> u32;
pub type ArdiaAppStartFn = unsafe extern "C" fn(engine: *const ArdiaEngineApi) -> i32;
pub type ArdiaAppPreTranslateMessageFn = unsafe extern "C" fn(message: *const c_void) -> i32;
pub type ArdiaAppStopFn = unsafe extern "C" fn();
pub type ArdiaAppStartFailureTextFn = unsafe extern "C" fn() -> *const c_char;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ArdiaEngineDisplay {
    pub size: u32,
    pub kind: u32,
    pub name: *const c_char,
    pub native_display: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ArdiaEngineWindowSurface {
    pub size: u32,
    pub kind: u32,
    pub window_handle: u64,
    pub native_display: *mut c_void,
    pub native_surface: *mut c_void,
    pub native_shell_surface: *mut c_void,
    pub native_toplevel: *mut c_void,
}

impl ArdiaEngineWindowSurface {
    pub fn new(kind: u32, window_handle: u64) -> Self {
        Self {
            size: size_of::<Self>() as u32,
            kind,
            window_handle,
            native_display: std::ptr::null_mut(),
            native_surface: std::ptr::null_mut(),
            native_shell_surface: std::ptr::null_mut(),
            native_toplevel: std::ptr::null_mut(),
        }
    }

    pub fn wayland(display: *mut c_void, shell: WaylandShell) -> Self {
        Self {
            native_display: display,
            native_surface: shell.surface,
            native_shell_surface: shell.shell_surface,
            native_toplevel: shell.toplevel,
            ..Self::new(ARDIA_ENGINE_SURFACE_WAYLAND, shell.surface as usize as u64)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaylandShell {
    pub surface: *mut c_void,
    pub shell_surface: *mut c_void,
    pub toplevel: *mut c_void,
}

pub type WaylandShellResolver = fn(surface: u64) -> Option<WaylandShell>;

static WAYLAND_SHELL_RESOLVER: std::sync::OnceLock<WaylandShellResolver> =
    std::sync::OnceLock::new();

pub fn set_wayland_shell_resolver(resolver: WaylandShellResolver) {
    let _ = WAYLAND_SHELL_RESOLVER.set(resolver);
}

pub fn resolve_wayland_shell(surface: u64) -> Option<WaylandShell> {
    WAYLAND_SHELL_RESOLVER
        .get()
        .and_then(|resolver| resolver(surface))
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArdiaEngineApi {
    pub version: u32,
    pub size: u32,
    pub set_event_sink: Option<SetSinkFn>,
    pub host_call: Option<HostCallFn>,
    pub engine_call: Option<AcEngineDispatch>,
    pub test_gate_refusal: Option<TestGateFn>,
    pub post_task: Option<PostTaskFn>,
    pub watch_fd: Option<WatchFdFn>,
    pub unwatch_fd: Option<UnwatchFdFn>,
    pub display: Option<DisplayFn>,
    pub attach_window: Option<AttachWindowFn>,
    pub detach_window: Option<DetachWindowFn>,
    pub set_question_handler: Option<SetQuestionHandlerFn>,
    pub set_display_dispatch: Option<SetDisplayDispatchFn>,
}

pub struct CField {
    pub c_name: &'static str,
    pub offset: usize,
    pub size: usize,
}

macro_rules! c_fields {
    ($ty:ty { $($rust:ident => $c:literal),+ $(,)? }) => {
        &[$(CField {
            c_name: $c,
            offset: offset_of!($ty, $rust),
            size: {
                const fn size_of_pointee<T>(_: *const T) -> usize {
                    size_of::<T>()
                }
                let table = std::mem::MaybeUninit::<$ty>::uninit();
                size_of_pointee(unsafe { &raw const (*table.as_ptr()).$rust })
            },
        }),+]
    };
}

pub const ENGINE_API_FIELDS: &[CField] = c_fields!(ArdiaEngineApi {
    version => "version",
    size => "size",
    set_event_sink => "setEventSink",
    host_call => "hostCall",
    engine_call => "engineCall",
    test_gate_refusal => "testGateRefusal",
    post_task => "postTask",
    watch_fd => "watchFd",
    unwatch_fd => "unwatchFd",
    display => "display",
    attach_window => "attachWindow",
    detach_window => "detachWindow",
    set_question_handler => "setQuestionHandler",
    set_display_dispatch => "setDisplayDispatch",
});

pub const DISPLAY_FIELDS: &[CField] = c_fields!(ArdiaEngineDisplay {
    size => "size",
    kind => "kind",
    name => "name",
    native_display => "nativeDisplay",
});

pub const WINDOW_SURFACE_FIELDS: &[CField] = c_fields!(ArdiaEngineWindowSurface {
    size => "size",
    kind => "kind",
    window_handle => "windowHandle",
    native_display => "nativeDisplay",
    native_surface => "nativeSurface",
    native_shell_surface => "nativeShellSurface",
    native_toplevel => "nativeToplevel",
});

#[repr(C)]
#[derive(Clone, Copy)]
struct TablePrefix {
    version: u32,
    size: u32,
}

impl ArdiaEngineApi {
    pub const EMPTY: Self = Self {
        version: 0,
        size: 0,
        set_event_sink: None,
        host_call: None,
        engine_call: None,
        test_gate_refusal: None,
        post_task: None,
        watch_fd: None,
        unwatch_fd: None,
        display: None,
        attach_window: None,
        detach_window: None,
        set_question_handler: None,
        set_display_dispatch: None,
    };

    #[allow(clippy::missing_safety_doc)]
    pub unsafe fn read(api: *const Self) -> EngineResult<Self> {
        if api.is_null() || !api.is_aligned() {
            return Err(EngineError::NotLoaded(
                "the engine gave no API table".into(),
            ));
        }
        let prefix = unsafe { api.cast::<TablePrefix>().read() };
        if prefix.version < ARDIA_ENGINE_API_MIN_VERSION {
            return Err(EngineError::NotLoaded(format!(
                "the engine speaks API version {}, this app needs {ARDIA_ENGINE_API_MIN_VERSION} or newer",
                prefix.version
            )));
        }
        if (prefix.size as usize) < ARDIA_ENGINE_API_V1_SIZE {
            return Err(EngineError::NotLoaded(format!(
                "the engine API table is {} bytes, too small",
                prefix.size
            )));
        }
        let covered = (prefix.size as usize).min(size_of::<Self>());
        let mut table = Self::EMPTY;
        let source = api.cast::<u8>();
        let target = (&mut table as *mut Self).cast::<u8>();
        for field in ENGINE_API_FIELDS {
            if field.offset + field.size <= covered {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        source.add(field.offset),
                        target.add(field.offset),
                        field.size,
                    )
                };
            }
        }
        Ok(table)
    }

    pub fn wayland_display(&self) -> Option<*mut c_void> {
        let display_fn = self.display?;
        let display = unsafe { display_fn() };
        if display.is_null() {
            return None;
        }
        let size = unsafe { display.cast::<u32>().read() } as usize;
        if size < offset_of!(ArdiaEngineDisplay, native_display) + size_of::<*mut c_void>() {
            return None;
        }
        let display = unsafe { &*display };
        (display.kind == ARDIA_ENGINE_SURFACE_WAYLAND && !display.native_display.is_null())
            .then_some(display.native_display)
    }

    pub fn speaks_v2(&self) -> bool {
        self.version >= 2
    }
}

pub fn host_reply_error(error: EngineError) -> EngineError {
    match &error {
        EngineError::Service { message, .. } if is_unsupported_reply(message) => {
            EngineError::Unsupported("answer that host call on this engine")
        }
        _ => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const HEADER: &str = include_str!("../include/ardia_engine_api.h");

    fn struct_body(name: &str) -> &'static str {
        let open = format!("typedef struct {name} {{");
        let start = HEADER
            .find(&open)
            .unwrap_or_else(|| panic!("the header declares {name}"))
            + open.len();
        let close = format!("}} {name};");
        let end = start
            + HEADER[start..]
                .find(&close)
                .unwrap_or_else(|| panic!("{name} is closed"));
        &HEADER[start..end]
    }

    const CALL: &str = "(ARDIA_CALL *";

    fn c_field(declaration: &str) -> (String, usize) {
        let declaration = declaration.trim();
        if let Some(open) = declaration.find(CALL) {
            let rest = &declaration[open + CALL.len()..];
            let name = &rest[..rest.find(')').expect("a function pointer closes its name")];
            return (name.trim().to_owned(), size_of::<usize>());
        }
        let name = declaration
            .rsplit(|c: char| c.is_whitespace() || c == '*')
            .next()
            .expect("a field has a name")
            .to_owned();
        let size = if declaration.contains('*') {
            size_of::<usize>()
        } else {
            match declaration.split_whitespace().next().unwrap() {
                "uint32_t" | "int32_t" => 4,
                "uint64_t" | "int64_t" | "double" => 8,
                other => panic!("teach the layout test the size of {other}"),
            }
        };
        (name, size)
    }

    fn c_layout(name: &str) -> (Vec<(String, usize, usize)>, usize) {
        let mut offset = 0usize;
        let mut align = 1usize;
        let mut fields = Vec::new();
        for declaration in struct_body(name).split(';') {
            if declaration.trim().is_empty() {
                continue;
            }
            let (field, size) = c_field(declaration);
            offset = offset.next_multiple_of(size);
            align = align.max(size);
            fields.push((field, offset, size));
            offset += size;
        }
        (fields, offset.next_multiple_of(align))
    }

    fn assert_mirrors(name: &str, rust: &[CField], rust_size: usize) {
        let (header, header_size) = c_layout(name);
        let mirrored: Vec<(String, usize, usize)> = rust
            .iter()
            .map(|field| (field.c_name.to_owned(), field.offset, field.size))
            .collect();
        assert_eq!(
            header, mirrored,
            "{name}: the header and the Rust mirror list the same fields at the same offsets"
        );
        assert_eq!(
            header_size, rust_size,
            "{name} has the same size in C and Rust"
        );
        let mut end = 0;
        for field in rust {
            assert!(
                field.offset >= end,
                "{name}.{} overlaps the field before it",
                field.c_name
            );
            end = field.offset + field.size;
        }
        assert_eq!(
            end.next_multiple_of(align_of_fields(rust)),
            rust_size,
            "{name}: the Rust field list covers the whole struct"
        );
    }

    fn align_of_fields(fields: &[CField]) -> usize {
        fields.iter().map(|field| field.size).max().unwrap_or(1)
    }

    fn defines() -> HashMap<&'static str, &'static str> {
        HEADER
            .lines()
            .filter_map(|line| line.trim().strip_prefix("#define "))
            .filter_map(|rest| {
                let (name, value) = rest.split_once(char::is_whitespace)?;
                Some((name, value.trim()))
            })
            .collect()
    }

    #[test]
    fn the_rust_tables_mirror_the_header_field_for_field() {
        assert_mirrors(
            "ArdiaEngineApi",
            ENGINE_API_FIELDS,
            size_of::<ArdiaEngineApi>(),
        );
        assert_mirrors(
            "ArdiaEngineDisplay",
            DISPLAY_FIELDS,
            size_of::<ArdiaEngineDisplay>(),
        );
        assert_mirrors(
            "ArdiaEngineWindowSurface",
            WINDOW_SURFACE_FIELDS,
            size_of::<ArdiaEngineWindowSurface>(),
        );
    }

    fn c_pointee(base: &str) -> String {
        match base {
            "char" => "char".into(),
            "void" => "void".into(),
            "wchar_t" => "wchar".into(),
            named if named.starts_with("Ardia") => named.into(),
            other => panic!("teach the signature test the C pointee {other}"),
        }
    }

    fn c_callback(name: &str) -> String {
        let marker = format!("{CALL}{name})");
        let line = HEADER
            .lines()
            .find(|line| line.starts_with("typedef ") && line.contains(&marker))
            .unwrap_or_else(|| panic!("the header declares the callback {name}"));
        let declaration = line
            .trim()
            .strip_prefix("typedef ")
            .unwrap()
            .trim_end_matches(';');
        let (ret, params) = c_signature(declaration);
        format!("fn({})->{ret}", params.join(","))
    }

    fn c_class(token: &str) -> String {
        let token = token.trim();
        if let Some(star) = token.find('*') {
            let before = token[..star].trim();
            let depth = token.matches('*').count();
            let (constant, base) = match before.strip_prefix("const ") {
                Some(base) => (true, base.trim()),
                None => (false, before),
            };
            return format!(
                "{} ptr{depth} {}",
                if constant { "const" } else { "mut" },
                c_pointee(base)
            );
        }
        let words: Vec<&str> = token.split_whitespace().collect();
        let ty = match words.as_slice() {
            [ty] => *ty,
            [.., ty, _name] => *ty,
            [] => "void",
        };
        match ty {
            "void" => "()".into(),
            "uint32_t" => "u32".into(),
            "int32_t" | "int" => "i32".into(),
            "uint64_t" => "u64".into(),
            callback if callback.starts_with("ArdiaEngine") => c_callback(callback),
            other => panic!("teach the signature test the C type {other}"),
        }
    }

    fn rust_pointee(path: &str) -> String {
        let last = path.trim().rsplit("::").next().unwrap_or(path);
        match last {
            "i8" | "u8" | "c_char" => "char".into(),
            "c_void" => "void".into(),
            named if named.starts_with("Ardia") => named.into(),
            other => panic!("teach the signature test the Rust pointee {other}"),
        }
    }

    fn rust_pointer(token: &str) -> Option<(bool, usize, String)> {
        let (constant, rest) = if let Some(rest) = token.strip_prefix("*const ") {
            (true, rest)
        } else {
            (false, token.strip_prefix("*mut ")?)
        };
        Some(match rust_pointer(rest.trim()) {
            Some((inner, depth, base)) => (inner, depth + 1, base),
            None => (constant, 1, rust_pointee(rest)),
        })
    }

    fn rust_class(token: &str) -> String {
        let token = token.trim();
        if let Some((constant, depth, base)) = rust_pointer(token) {
            return format!(
                "{} ptr{depth} {base}",
                if constant { "const" } else { "mut" }
            );
        }
        match token {
            "" | "()" => "()".into(),
            "u32" | "i32" | "u64" => token.into(),
            callback if callback.contains("fn(") => {
                let (ret, params) = rust_signature(callback);
                format!("fn({})->{ret}", params.join(","))
            }
            other => panic!("teach the signature test the Rust type {other}"),
        }
    }

    fn top_level_split(text: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        let (mut depth, mut start) = (0i32, 0);
        for (at, c) in text.char_indices() {
            match c {
                '(' | '<' => depth += 1,
                ')' | '>' if !text[..at].ends_with('-') => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(&text[start..at]);
                    start = at + 1;
                }
                _ => {}
            }
        }
        if !text[start..].trim().is_empty() {
            parts.push(&text[start..]);
        }
        parts
    }

    fn c_signature(declaration: &str) -> (String, Vec<String>) {
        let open = declaration
            .find(CALL)
            .unwrap_or_else(|| panic!("{declaration} pins its calling convention with ARDIA_CALL"));
        let ret = c_class(&declaration[..open]);
        let after_name = open + declaration[open..].find(")(").expect("a parameter list") + 2;
        let params = &declaration[after_name..declaration.rfind(')').unwrap()];
        let params = if params.trim() == "void" {
            Vec::new()
        } else {
            top_level_split(params).into_iter().map(c_class).collect()
        };
        (ret, params)
    }

    fn rust_signature(type_name: &str) -> (String, Vec<String>) {
        let inner = type_name
            .strip_prefix("core::option::Option<")
            .and_then(|rest| rest.strip_suffix('>'))
            .unwrap_or(type_name);
        assert!(
            inner.contains("extern \"C\" fn("),
            "{type_name} uses the C calling convention"
        );
        let open = inner.find("fn(").expect("a Rust fn type") + 3;
        let mut depth = 1;
        let mut close = open;
        for (at, c) in inner[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = open + at;
                        break;
                    }
                }
                _ => {}
            }
        }
        let params = top_level_split(&inner[open..close])
            .into_iter()
            .map(rust_class)
            .collect();
        let ret = inner[close + 1..]
            .trim()
            .strip_prefix("->")
            .map_or_else(|| "()".to_owned(), rust_class);
        (ret, params)
    }

    #[test]
    fn function_signatures_match_the_header() {
        use std::any::type_name;
        fn type_of<T>(_: &T) -> &'static str {
            type_name::<T>()
        }
        let table = ArdiaEngineApi::EMPTY;
        let fields: &[(&str, &str)] = &[
            ("setEventSink", type_of(&table.set_event_sink)),
            ("hostCall", type_of(&table.host_call)),
            ("engineCall", type_of(&table.engine_call)),
            ("testGateRefusal", type_of(&table.test_gate_refusal)),
            ("postTask", type_of(&table.post_task)),
            ("watchFd", type_of(&table.watch_fd)),
            ("unwatchFd", type_of(&table.unwatch_fd)),
            ("display", type_of(&table.display)),
            ("attachWindow", type_of(&table.attach_window)),
            ("detachWindow", type_of(&table.detach_window)),
            ("setQuestionHandler", type_of(&table.set_question_handler)),
            ("setDisplayDispatch", type_of(&table.set_display_dispatch)),
        ];
        let declarations: Vec<&str> = struct_body("ArdiaEngineApi")
            .split(';')
            .map(str::trim)
            .filter(|declaration| declaration.contains('(') && declaration.contains('*'))
            .collect();
        assert_eq!(
            declarations.len(),
            fields.len(),
            "every function in the table has a Rust type checked here"
        );
        for (declaration, (name, rust)) in declarations.iter().zip(fields) {
            assert!(
                declaration.contains(&format!("{CALL}{name})")),
                "{name} is in order and pins ARDIA_CALL"
            );
            assert_eq!(
                c_signature(declaration),
                rust_signature(rust),
                "{name}: {declaration} against {rust}"
            );
        }
        let typedefs: &[(&str, &str)] = &[
            ("ArdiaEngineReply", type_name::<AcEngineReply>()),
            (
                "ArdiaEngineEventSink",
                type_name::<crate::abi::AcEngineEvent>(),
            ),
            ("ArdiaEngineTask", type_name::<EngineTaskFn>()),
            ("ArdiaEngineFdReady", type_name::<FdReadyFn>()),
            ("ArdiaEngineAsk", type_name::<AskFn>()),
            (
                "ArdiaAppAbiVersionFunction",
                type_name::<ArdiaAppAbiVersionFn>(),
            ),
            ("ArdiaAppStartFunction", type_name::<ArdiaAppStartFn>()),
            (
                "ArdiaAppPreTranslateFunction",
                type_name::<ArdiaAppPreTranslateMessageFn>(),
            ),
            ("ArdiaAppStopFunction", type_name::<ArdiaAppStopFn>()),
            (
                "ArdiaAppStartFailureTextFunction",
                type_name::<ArdiaAppStartFailureTextFn>(),
            ),
        ];
        for (name, rust) in typedefs {
            let marker = format!("{CALL}{name})");
            let line = HEADER
                .lines()
                .find(|line| line.starts_with("typedef ") && line.contains(&marker))
                .unwrap_or_else(|| panic!("the header declares {name}"));
            let declaration = line
                .trim()
                .strip_prefix("typedef ")
                .unwrap()
                .trim_end_matches(';');
            assert_eq!(
                c_signature(declaration),
                rust_signature(rust),
                "{name}: {declaration} against {rust}"
            );
        }
    }

    #[test]
    fn the_signature_check_catches_a_narrowed_parameter() {
        assert_ne!(
            c_signature(
                "int32_t (ARDIA_CALL *postTask)(uint32_t delayMicroseconds, ArdiaEngineTask task, void *context)"
            ),
            rust_signature(std::any::type_name::<PostTaskFn>())
        );
    }

    #[test]
    fn the_signature_check_tells_callbacks_and_pointers_apart() {
        let post_task = rust_signature(std::any::type_name::<PostTaskFn>());
        for drifted in [
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineReply task, void *context)",
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineFdReady task, void *context)",
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, void *task, void *context)",
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineTask task, const char *context)",
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineTask task, const void *context)",
            "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineTask task, void **context)",
        ] {
            assert_ne!(c_signature(drifted), post_task, "{drifted}");
        }
        assert_eq!(
            c_signature(
                "int32_t (ARDIA_CALL *postTask)(uint64_t delayMicroseconds, ArdiaEngineTask task, void *context)"
            ),
            post_task
        );
        assert_ne!(
            c_class("const ArdiaEngineDisplay *"),
            rust_class("*const ardia_engine::engine_api::ArdiaEngineWindowSurface")
        );
    }

    #[test]
    #[should_panic(expected = "pins its calling convention")]
    fn a_function_pointer_without_ardia_call_is_refused() {
        c_signature("void (*unwatchFd)(uint64_t watch)");
    }

    #[test]
    fn every_function_pointer_in_the_header_pins_the_calling_convention() {
        for line in HEADER.lines() {
            if line.contains("(*") {
                panic!("{line} declares a function pointer without ARDIA_CALL");
            }
        }
        assert_eq!(
            HEADER.matches(CALL).count(),
            ENGINE_API_FIELDS
                .iter()
                .filter(|field| field.c_name != "version" && field.c_name != "size")
                .count()
                + 12,
            "every table field and every typedef pins ARDIA_CALL"
        );
    }

    #[test]
    fn the_header_constants_match_the_rust_ones() {
        let defined = defines();
        let number = |name: &str| -> i64 {
            let text = defined[name].trim_end_matches('u');
            match text.strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16).unwrap(),
                None => text.parse().unwrap(),
            }
        };
        assert_eq!(
            number("ARDIA_ENGINE_API_VERSION"),
            i64::from(ARDIA_ENGINE_API_VERSION)
        );
        assert_eq!(
            number("ARDIA_ENGINE_API_MIN_VERSION"),
            i64::from(ARDIA_ENGINE_API_MIN_VERSION)
        );
        assert_eq!(
            number("ARDIA_ENGINE_API_V1_SIZE") as usize,
            ARDIA_ENGINE_API_V1_SIZE
        );
        assert_eq!(
            number("ARDIA_APP_ABI_VERSION"),
            i64::from(ARDIA_APP_ABI_VERSION)
        );
        for (name, value) in [
            ("ARDIA_ENGINE_OK", ARDIA_ENGINE_OK),
            (
                "ARDIA_ENGINE_ERROR_UNSUPPORTED",
                ARDIA_ENGINE_ERROR_UNSUPPORTED,
            ),
            (
                "ARDIA_ENGINE_ERROR_BAD_ARGUMENT",
                ARDIA_ENGINE_ERROR_BAD_ARGUMENT,
            ),
            (
                "ARDIA_ENGINE_ERROR_WRONG_THREAD",
                ARDIA_ENGINE_ERROR_WRONG_THREAD,
            ),
            ("ARDIA_ENGINE_ERROR_STOPPING", ARDIA_ENGINE_ERROR_STOPPING),
            ("ARDIA_APP_START_OK", ARDIA_APP_START_OK),
        ] {
            assert_eq!(number(name), i64::from(value), "{name}");
        }
        for (name, value) in [
            ("ARDIA_ENGINE_FD_READABLE", ARDIA_ENGINE_FD_READABLE),
            ("ARDIA_ENGINE_FD_WRITABLE", ARDIA_ENGINE_FD_WRITABLE),
            ("ARDIA_ENGINE_SURFACE_NONE", ARDIA_ENGINE_SURFACE_NONE),
            ("ARDIA_ENGINE_SURFACE_WIN32", ARDIA_ENGINE_SURFACE_WIN32),
            ("ARDIA_ENGINE_SURFACE_X11", ARDIA_ENGINE_SURFACE_X11),
            ("ARDIA_ENGINE_SURFACE_WAYLAND", ARDIA_ENGINE_SURFACE_WAYLAND),
            (
                "ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE",
                ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE,
            ),
        ] {
            assert_eq!(number(name), i64::from(value), "{name}");
        }
        for (name, value) in [
            ("ARDIA_APP_ABI_VERSION_SYMBOL", ARDIA_APP_ABI_VERSION_SYMBOL),
            ("ARDIA_APP_START_SYMBOL", ARDIA_APP_START_SYMBOL),
            (
                "ARDIA_APP_PRE_TRANSLATE_MESSAGE_SYMBOL",
                ARDIA_APP_PRE_TRANSLATE_MESSAGE_SYMBOL,
            ),
            ("ARDIA_APP_STOP_SYMBOL", ARDIA_APP_STOP_SYMBOL),
            (
                "ARDIA_APP_START_FAILURE_SYMBOL",
                ARDIA_APP_START_FAILURE_SYMBOL,
            ),
            (
                "ARDIA_APP_START_FAILURE_TEXT_SYMBOL",
                ARDIA_APP_START_FAILURE_TEXT_SYMBOL,
            ),
        ] {
            assert_eq!(defined[name], format!("{value:?}"), "{name}");
        }
        let library = format!("{ARDIA_APP_LIBRARY_NAME:?}");
        assert!(
            HEADER
                .lines()
                .filter_map(|line| line.trim().strip_prefix("#define ARDIA_APP_LIBRARY_NAME "))
                .any(|value| value.trim() == library)
        );
    }

    #[test]
    fn the_header_declares_every_app_entry_point() {
        for typedef in [
            "typedef uint32_t (ARDIA_CALL *ArdiaAppAbiVersionFunction)(void);",
            "typedef int32_t (ARDIA_CALL *ArdiaAppStartFunction)(const ArdiaEngineApi *engine);",
            "typedef int32_t (ARDIA_CALL *ArdiaAppPreTranslateFunction)(const void *message);",
            "typedef void (ARDIA_CALL *ArdiaAppStopFunction)(void);",
            "typedef const char *(ARDIA_CALL *ArdiaAppStartFailureTextFunction)(void);",
        ] {
            assert!(HEADER.contains(typedef), "the header declares {typedef}");
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn sixty_four_bit_layout_is_pinned() {
        assert_eq!(ARDIA_ENGINE_API_V1_SIZE, 40);
        assert_eq!(size_of::<ArdiaEngineApi>(), 104);
        assert_eq!(offset_of!(ArdiaEngineApi, set_event_sink), 8);
        assert_eq!(offset_of!(ArdiaEngineApi, host_call), 16);
        assert_eq!(offset_of!(ArdiaEngineApi, engine_call), 24);
        assert_eq!(offset_of!(ArdiaEngineApi, test_gate_refusal), 32);
        assert_eq!(offset_of!(ArdiaEngineApi, post_task), 40);
        assert_eq!(offset_of!(ArdiaEngineApi, watch_fd), 48);
        assert_eq!(offset_of!(ArdiaEngineApi, unwatch_fd), 56);
        assert_eq!(offset_of!(ArdiaEngineApi, display), 64);
        assert_eq!(offset_of!(ArdiaEngineApi, attach_window), 72);
        assert_eq!(offset_of!(ArdiaEngineApi, detach_window), 80);
        assert_eq!(offset_of!(ArdiaEngineApi, set_question_handler), 88);
        assert_eq!(offset_of!(ArdiaEngineApi, set_display_dispatch), 96);
        assert_eq!(size_of::<ArdiaEngineDisplay>(), 24);
        assert_eq!(offset_of!(ArdiaEngineDisplay, name), 8);
        assert_eq!(offset_of!(ArdiaEngineDisplay, native_display), 16);
        assert_eq!(size_of::<ArdiaEngineWindowSurface>(), 48);
        assert_eq!(offset_of!(ArdiaEngineWindowSurface, window_handle), 8);
        assert_eq!(offset_of!(ArdiaEngineWindowSurface, native_display), 16);
        assert_eq!(offset_of!(ArdiaEngineWindowSurface, native_surface), 24);
        assert_eq!(
            offset_of!(ArdiaEngineWindowSurface, native_shell_surface),
            ARDIA_ENGINE_WINDOW_SURFACE_V1_SIZE as usize
        );
        assert_eq!(offset_of!(ArdiaEngineWindowSurface, native_toplevel), 40);
    }

    #[repr(C)]
    struct V1Table {
        version: u32,
        size: u32,
        set_event_sink: Option<SetSinkFn>,
        host_call: Option<HostCallFn>,
        engine_call: Option<AcEngineDispatch>,
        test_gate_refusal: Option<TestGateFn>,
    }

    unsafe extern "C" fn no_sink(_: Option<crate::abi::AcEngineEvent>, _: *mut c_void) {}
    unsafe extern "C" fn posted(_: u64, _: EngineTaskFn, _: *mut c_void) -> i32 {
        ARDIA_ENGINE_OK
    }

    #[test]
    fn a_v1_table_reads_without_touching_bytes_past_its_size() {
        assert_eq!(size_of::<V1Table>(), ARDIA_ENGINE_API_V1_SIZE);
        let v1 = Box::new(V1Table {
            version: 1,
            size: ARDIA_ENGINE_API_V1_SIZE as u32,
            set_event_sink: Some(no_sink),
            host_call: None,
            engine_call: None,
            test_gate_refusal: None,
        });
        let read = unsafe { ArdiaEngineApi::read((&*v1 as *const V1Table).cast()) }.unwrap();
        assert_eq!(read.version, 1);
        assert!(read.set_event_sink.is_some());
        assert!(read.post_task.is_none() && read.set_question_handler.is_none());
        assert!(!read.speaks_v2());
    }

    #[test]
    fn fields_past_the_stated_size_stay_empty() {
        let mut full = ArdiaEngineApi::EMPTY;
        full.version = 2;
        full.post_task = Some(posted);
        full.size = (offset_of!(ArdiaEngineApi, post_task) + 4) as u32;
        let read = unsafe { ArdiaEngineApi::read(&full) }.unwrap();
        assert!(read.post_task.is_none(), "half a field is never read");
        full.size = size_of::<ArdiaEngineApi>() as u32;
        let read = unsafe { ArdiaEngineApi::read(&full) }.unwrap();
        assert!(read.post_task.is_some() && read.speaks_v2());
        full.version = 7;
        full.size = 4096;
        let read = unsafe { ArdiaEngineApi::read(&full) }.unwrap();
        assert!(
            read.post_task.is_some(),
            "a newer, longer table is read up to the fields this app knows"
        );
    }

    #[test]
    fn old_or_short_tables_are_refused() {
        let mut table = ArdiaEngineApi::EMPTY;
        table.size = size_of::<ArdiaEngineApi>() as u32;
        assert!(unsafe { ArdiaEngineApi::read(&table) }.is_err());
        table.version = 1;
        table.size = 8;
        assert!(unsafe { ArdiaEngineApi::read(&table) }.is_err());
        assert!(unsafe { ArdiaEngineApi::read(std::ptr::null()) }.is_err());
    }

    #[test]
    fn unsupported_replies_become_unsupported_errors() {
        for message in [
            "unsupported",
            "unknown verb",
            "unknown method",
            "the ardia command is not on Windows yet",
        ] {
            assert!(matches!(
                host_reply_error(EngineError::Service {
                    service: "tab.op".into(),
                    message: message.into(),
                }),
                EngineError::Unsupported(_)
            ));
        }
        let other = EngineError::Service {
            service: "tab.show".into(),
            message: "no such tab".into(),
        };
        assert_eq!(host_reply_error(other.clone()), other);
    }
}
