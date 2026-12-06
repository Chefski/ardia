use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rquickjs::loader::{Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{Context, Ctx, Function, Module, Object, Runtime, Value};

use crate::engine::{
    CallId, EngineEnv, EngineFactory, EngineLimits, ErrorKind, HandlerId, RenderOutput,
    ScriptEngine, ScriptError, ViewId,
};
use crate::host_module::{BUILTIN_MODULES, HostRegistry};
use crate::loader::{ModuleSource, normalize, probe};
use crate::transpile::{TranspileError, transpile};
use crate::ui_runtime::{
    jsx_runtime_source, runtime_source, ui_module_source, widgets_module_source,
};

pub struct QuickJsFactory;

impl EngineFactory for QuickJsFactory {
    fn create(&self, env: EngineEnv) -> Result<Box<dyn ScriptEngine>, ScriptError> {
        QuickJsEngine::new(env).map(|engine| Box::new(engine) as Box<dyn ScriptEngine>)
    }
}

pub struct Watchdog {
    origin: Instant,
    deadline_ns: AtomicU64,
    tripped: AtomicBool,
}

impl Watchdog {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            deadline_ns: AtomicU64::new(0),
            tripped: AtomicBool::new(false),
        }
    }

    pub fn arm(&self, budget: Duration) {
        self.tripped.store(false, Ordering::Relaxed);
        let deadline = self.origin.elapsed().saturating_add(budget).as_nanos();
        let deadline = u64::try_from(deadline).unwrap_or(u64::MAX).max(1);
        self.deadline_ns.store(deadline, Ordering::Relaxed);
    }

    pub fn disarm(&self) -> bool {
        self.deadline_ns.store(0, Ordering::Relaxed);
        self.tripped.swap(false, Ordering::Relaxed)
    }

    pub fn should_interrupt(&self) -> bool {
        let deadline = self.deadline_ns.load(Ordering::Relaxed);
        if deadline == 0 {
            return false;
        }
        let now = u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if now >= deadline {
            self.tripped.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}

struct ShellResolver {
    host: Arc<HostRegistry>,
    sources: Arc<dyn ModuleSource>,
}

impl Resolver for ShellResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if BUILTIN_MODULES.contains(&name) || self.host.get(name).is_some() {
            return Ok(name.to_owned());
        }
        let normalized = normalize(base, name).ok_or_else(|| {
            rquickjs::Error::new_resolving_message(
                base,
                name,
                "the specifier is not a safe module path",
            )
        })?;
        probe(self.sources.as_ref(), &normalized)
            .ok_or_else(|| rquickjs::Error::new_resolving_message(base, name, "no such module"))
    }
}

struct ShellLoader {
    host: Arc<HostRegistry>,
    sources: Arc<dyn ModuleSource>,
    widget_names: Arc<[String]>,
    last_transpile_error: Arc<Mutex<Option<TranspileError>>>,
}

impl Loader for ShellLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let source = match name {
            "ardia/ui" => ui_module_source(),
            "ardia/ui/jsx-runtime" => jsx_runtime_source().to_owned(),
            "ardia/widgets" => widgets_module_source(&self.widget_names),
            _ => match self.host.get(name) {
                Some(module) => module.js_source(),
                None => {
                    let raw = self.sources.read(name).ok_or_else(|| {
                        rquickjs::Error::new_loading_message(
                            name,
                            "the module source is unreadable",
                        )
                    })?;
                    match transpile(name, &raw) {
                        Ok(code) => code,
                        Err(error) => {
                            let message = error.to_string();
                            *self.last_transpile_error.lock() = Some(error);
                            return Err(rquickjs::Error::new_loading_message(name, message));
                        }
                    }
                }
            },
        };
        Module::declare(ctx.clone(), name, source)
    }
}

pub struct QuickJsEngine {
    runtime: Runtime,
    context: Context,
    watchdog: Arc<Watchdog>,
    limits: EngineLimits,
    render_calls: u64,
    poisoned: bool,
    last_transpile_error: Arc<Mutex<Option<TranspileError>>>,
}

struct Thrown {
    name: Option<String>,
    message: String,
    stack: Option<String>,
}

const MAX_MESSAGE_BYTES: usize = 16 * 1024;

fn clip(mut text: String) -> String {
    if text.len() > MAX_MESSAGE_BYTES {
        let mut cut = MAX_MESSAGE_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    text
}

fn describe_value(value: Value<'_>) -> Thrown {
    if let Some(object) = value.as_object() {
        let read = |key: &str| object.get::<_, Option<String>>(key).ok().flatten();
        let message = read("message").unwrap_or_else(|| "a script threw an object".to_owned());
        return Thrown {
            name: read("name"),
            message: clip(message),
            stack: read("stack").map(clip),
        };
    }
    let message = if let Some(text) = value.as_string() {
        text.to_string().unwrap_or_default()
    } else if let Some(number) = value.as_number() {
        number.to_string()
    } else if value.is_null() {
        "null".to_owned()
    } else if value.is_undefined() {
        "undefined".to_owned()
    } else {
        format!("a script threw a {}", value.type_name())
    };
    Thrown {
        name: None,
        message: clip(message),
        stack: None,
    }
}

fn describe(ctx: &Ctx<'_>, error: rquickjs::Error) -> Thrown {
    match error {
        rquickjs::Error::Exception => describe_value(ctx.catch()),
        other => Thrown {
            name: Some("InternalError".to_owned()),
            message: clip(other.to_string()),
            stack: None,
        },
    }
}

fn ui<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
    ctx.globals().get("__ardiaUi")
}

fn host<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
    ctx.globals().get("__ardiaHost")
}

impl QuickJsEngine {
    pub fn new(env: EngineEnv) -> Result<Self, ScriptError> {
        let runtime = Runtime::new().map_err(|error| ScriptError::internal(error.to_string()))?;
        runtime.set_memory_limit(env.limits.memory_bytes);
        runtime.set_gc_threshold((env.limits.memory_bytes / 4).max(1024 * 1024));
        runtime.set_max_stack_size(env.limits.max_stack_bytes);
        let watchdog = Arc::new(Watchdog::new());
        let interrupt = watchdog.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || interrupt.should_interrupt())));
        let last_transpile_error = Arc::new(Mutex::new(None));
        runtime.set_loader(
            ShellResolver {
                host: env.host.clone(),
                sources: env.sources.clone(),
            },
            ShellLoader {
                host: env.host.clone(),
                sources: env.sources.clone(),
                widget_names: env.widget_names.clone(),
                last_transpile_error: last_transpile_error.clone(),
            },
        );
        let context =
            Context::full(&runtime).map_err(|error| ScriptError::internal(error.to_string()))?;
        let mut engine = Self {
            runtime,
            context,
            watchdog,
            limits: env.limits,
            render_calls: 0,
            poisoned: false,
            last_transpile_error,
        };
        let source = runtime_source(env.limits.max_nodes);
        let host_registry = env.host.clone();
        let link = env.link;
        engine.turn(move |ctx| {
            let native = Object::new(ctx.clone())?;
            let sync_host = host_registry.clone();
            native.set(
                "callSync",
                Function::new(
                    ctx.clone(),
                    move |module: String, name: String, args: String| {
                        sync_host.call_sync(&module, &name, &args)
                    },
                )?,
            )?;
            let async_host = host_registry;
            native.set(
                "callAsync",
                Function::new(
                    ctx.clone(),
                    move |call: f64, module: String, name: String, args: String| {
                        let call = if call.is_finite() && call >= 0.0 {
                            call as CallId
                        } else {
                            0
                        };
                        async_host.call_async(call, &module, &name, &args, &link);
                    },
                )?,
            )?;
            native.set(
                "log",
                Function::new(ctx.clone(), |level: String, message: String| {
                    let message = clip(message);
                    match level.as_str() {
                        "error" => log::error!(target: "ardia_shell::script", "{message}"),
                        "warn" => log::warn!(target: "ardia_shell::script", "{message}"),
                        "debug" => log::debug!(target: "ardia_shell::script", "{message}"),
                        _ => log::info!(target: "ardia_shell::script", "{message}"),
                    }
                })?,
            )?;
            ctx.globals().set("__ardiaNative", native)?;
            ctx.eval::<(), _>(source)?;
            Ok(())
        })?;
        Ok(engine)
    }

    pub fn memory_used(&self) -> usize {
        usize::try_from(self.runtime.memory_usage().memory_used_size).unwrap_or(usize::MAX)
    }

    fn turn<R>(
        &mut self,
        body: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<R>,
    ) -> Result<R, ScriptError> {
        self.watchdog.arm(self.limits.turn_budget);
        let outcome = self.context.with(|ctx| {
            let result = body(&ctx).map_err(|error| describe(&ctx, error));
            let drained = ctx.drain_jobs().map_err(|job| match job.into_value(&ctx) {
                Ok(value) => describe_value(value),
                Err(error) => describe(&ctx, error),
            });
            match (result, drained) {
                (Err(thrown), _) | (Ok(_), Err(thrown)) => Err(thrown),
                (Ok(value), Ok(())) => Ok(value),
            }
        });
        let tripped = self.watchdog.disarm();
        outcome.map_err(|thrown| self.classify(thrown, tripped))
    }

    fn classify(&mut self, thrown: Thrown, tripped: bool) -> ScriptError {
        let budget = self.limits.turn_budget.as_millis();
        if tripped {
            return ScriptError {
                kind: ErrorKind::Timeout,
                message: format!(
                    "the script ran past its {budget} ms turn budget and was interrupted"
                ),
                stack: thrown.stack,
            };
        }
        let lowered = thrown.message.to_ascii_lowercase();
        if lowered.contains("out of memory") {
            self.poisoned = true;
            return ScriptError {
                kind: ErrorKind::OutOfMemory,
                message: format!(
                    "the script exceeded its {} MB heap limit",
                    self.limits.memory_bytes / (1024 * 1024)
                ),
                stack: thrown.stack,
            };
        }
        let kind = match thrown.name.as_deref() {
            Some("SyntaxError") => ErrorKind::Syntax,
            _ => ErrorKind::Exception,
        };
        let message = match &thrown.name {
            Some(name) if !thrown.message.starts_with(name.as_str()) => {
                format!("{name}: {}", thrown.message)
            }
            _ => thrown.message,
        };
        ScriptError {
            kind,
            message,
            stack: thrown.stack,
        }
    }
}

fn is_link_failure(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    [
        "could not find export",
        "ambiguous export",
        "resolving module",
        "resolve module",
        "no such module",
        "loading module",
        "not a safe module path",
    ]
    .iter()
    .any(|needle| lowered.contains(needle))
}

impl ScriptEngine for QuickJsEngine {
    fn load(&mut self, specifier: &str) -> Result<(), ScriptError> {
        self.last_transpile_error.lock().take();
        let start = specifier.to_owned();
        self.turn(move |ctx| {
            let load: Function = ui(ctx)?.get("load")?;
            load.call::<_, ()>((start,))
        })?;
        let query = specifier.to_owned();
        let status = self.turn(move |ctx| {
            let status: Function = ui(ctx)?.get("loadStatus")?;
            status.call::<_, String>((query,))
        });
        let transpile_error = self.last_transpile_error.lock().take();
        match status {
            Ok(state) if state == "ok" => Ok(()),
            Ok(state) => Err(ScriptError::new(
                ErrorKind::Link,
                format!(
                    "{specifier} did not finish loading ({state}); top-level await on host calls is not supported"
                ),
            )),
            Err(error) => {
                if let Some(transpile_error) = transpile_error {
                    return Err(ScriptError::new(
                        ErrorKind::Syntax,
                        transpile_error.to_string(),
                    ));
                }
                if matches!(error.kind, ErrorKind::Syntax | ErrorKind::Exception)
                    && is_link_failure(&error.message)
                {
                    return Err(ScriptError {
                        kind: ErrorKind::Link,
                        ..error
                    });
                }
                Err(error)
            }
        }
    }

    fn mount(
        &mut self,
        view: ViewId,
        specifier: &str,
        export: &str,
        props_json: &str,
    ) -> Result<(), ScriptError> {
        let arguments = (
            view as f64,
            specifier.to_owned(),
            export.to_owned(),
            props_json.to_owned(),
        );
        self.turn(move |ctx| {
            let mount: Function = ui(ctx)?.get("mount")?;
            mount.call::<_, ()>(arguments)
        })
    }

    fn unmount(&mut self, view: ViewId) {
        let _ = self.turn(move |ctx| {
            let unmount: Function = ui(ctx)?.get("unmount")?;
            unmount.call::<_, ()>((view as f64,))
        });
    }

    fn render(&mut self, view: ViewId) -> Result<RenderOutput, ScriptError> {
        self.render_calls += 1;
        let wire = self.turn(move |ctx| {
            let render: Function = ui(ctx)?.get("render")?;
            render.call::<_, String>((view as f64,))
        })?;
        Ok(RenderOutput { wire })
    }

    fn dispatch(
        &mut self,
        view: ViewId,
        generation: u64,
        handler: HandlerId,
        payload_json: &str,
    ) -> Result<bool, ScriptError> {
        let arguments = (
            view as f64,
            generation as f64,
            handler as f64,
            payload_json.to_owned(),
        );
        self.turn(move |ctx| {
            let dispatch: Function = ui(ctx)?.get("dispatch")?;
            dispatch.call::<_, bool>(arguments)
        })
    }

    fn settle(&mut self, call: CallId, outcome: Result<String, String>) -> Result<(), ScriptError> {
        let (ok, payload) = match outcome {
            Ok(payload) => (true, payload),
            Err(message) => (false, message),
        };
        self.turn(move |ctx| {
            let settle: Function = host(ctx)?.get("settle")?;
            settle.call::<_, ()>((call as f64, ok, payload))
        })
    }

    fn emit(&mut self, module: &str, event: &str, payload_json: &str) -> Result<(), ScriptError> {
        let arguments = (module.to_owned(), event.to_owned(), payload_json.to_owned());
        self.turn(move |ctx| {
            let emit: Function = host(ctx)?.get("emit")?;
            emit.call::<_, ()>(arguments)
        })
    }

    fn take_dirty(&mut self) -> Result<Vec<ViewId>, ScriptError> {
        let encoded = self.turn(|ctx| {
            let take: Function = ui(ctx)?.get("takeDirty")?;
            take.call::<_, String>(())
        })?;
        let ids: Vec<f64> = serde_json::from_str(&encoded)
            .map_err(|error| ScriptError::internal(error.to_string()))?;
        Ok(ids
            .into_iter()
            .filter(|id| id.is_finite() && *id >= 0.0)
            .map(|id| id as ViewId)
            .collect())
    }

    fn render_calls(&self) -> u64 {
        self.render_calls
    }

    fn is_poisoned(&self) -> bool {
        self.poisoned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_trips_only_after_the_deadline() {
        let watchdog = Watchdog::new();
        assert!(!watchdog.should_interrupt());
        watchdog.arm(Duration::from_secs(60));
        assert!(!watchdog.should_interrupt());
        watchdog.arm(Duration::ZERO);
        assert!(watchdog.should_interrupt());
        assert!(watchdog.disarm());
        assert!(!watchdog.should_interrupt());
        assert!(!watchdog.disarm());
    }

    #[test]
    fn link_failures_are_recognised() {
        assert!(is_link_failure(
            "SyntaxError: Could not find export 'nope' in module 'ardia/test'"
        ));
        assert!(!is_link_failure("TypeError: x is not a function"));
    }
}
