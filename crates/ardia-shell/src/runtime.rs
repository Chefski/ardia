use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use parking_lot::{Mutex, RwLock};
use serde_json::Value as JsonValue;

use crate::engine::{
    CallId, EngineEnv, EngineFactory, EngineLimits, ErrorKind, HandlerId, ScriptEngine,
    ScriptError, ViewId,
};
use crate::host_module::{HostEmitter, HostExportKind, HostModule, HostRegistry};
use crate::loader::{MemorySource, ModuleSource};
use crate::quickjs::QuickJsFactory;
use crate::snapshot::Snapshot;
use crate::style::{StyleCache, ThemePalette};
use crate::widgets::NativeWidgetRegistry;

pub const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct MountSpec {
    pub specifier: String,
    pub export: String,
    pub props: JsonValue,
}

impl MountSpec {
    pub fn new(specifier: impl Into<String>) -> Self {
        Self {
            specifier: specifier.into(),
            export: "default".to_owned(),
            props: JsonValue::Object(Default::default()),
        }
    }

    pub fn export(mut self, export: impl Into<String>) -> Self {
        self.export = export.into();
        self
    }

    pub fn props(mut self, props: JsonValue) -> Self {
        self.props = props;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewFailure {
    pub view: ViewId,
    pub error: ScriptError,
}

#[derive(Clone, Debug)]
pub enum ViewUpdate {
    Live(Arc<Snapshot>),
    Failed(Arc<ViewFailure>),
}

pub struct Mailbox {
    slot: Mutex<Option<ViewUpdate>>,
    waker: Mutex<Option<UnboundedSender<()>>>,
    posts: AtomicU64,
}

impl Mailbox {
    pub fn new(waker: Option<UnboundedSender<()>>) -> Self {
        Self {
            slot: Mutex::new(None),
            waker: Mutex::new(waker),
            posts: AtomicU64::new(0),
        }
    }

    pub fn post(&self, update: ViewUpdate) {
        *self.slot.lock() = Some(update);
        self.posts.fetch_add(1, Ordering::Release);
        if let Some(waker) = self.waker.lock().as_ref() {
            let _ = waker.unbounded_send(());
        }
    }

    pub fn take(&self) -> Option<ViewUpdate> {
        self.slot.lock().take()
    }

    pub fn posts(&self) -> u64 {
        self.posts.load(Ordering::Acquire)
    }
}

#[derive(Default, Debug)]
pub struct RuntimeStats {
    pub js_renders: AtomicU64,
    pub commits: AtomicU64,
    pub events: AtomicU64,
    pub failures: AtomicU64,
    pub engine_starts: AtomicU64,
    pub last_js_render_ns: AtomicU64,
    pub last_snapshot_ns: AtomicU64,
    pub last_invalidation_ns: AtomicU64,
}

impl RuntimeStats {
    pub fn js_renders(&self) -> u64 {
        self.js_renders.load(Ordering::Acquire)
    }

    pub fn commits(&self) -> u64 {
        self.commits.load(Ordering::Acquire)
    }

    pub fn last_invalidation(&self) -> Duration {
        Duration::from_nanos(self.last_invalidation_ns.load(Ordering::Acquire))
    }

    pub fn last_js_render(&self) -> Duration {
        Duration::from_nanos(self.last_js_render_ns.load(Ordering::Acquire))
    }

    pub fn last_snapshot(&self) -> Duration {
        Duration::from_nanos(self.last_snapshot_ns.load(Ordering::Acquire))
    }
}

pub(crate) enum WorkerMsg {
    Load {
        specifier: String,
        reply: SyncSender<Result<(), ScriptError>>,
    },
    Mount {
        view: ViewId,
        spec: MountSpec,
        mailbox: Arc<Mailbox>,
    },
    Unmount {
        view: ViewId,
    },
    Reload {
        view: ViewId,
    },
    Event {
        view: ViewId,
        generation: u64,
        handler: HandlerId,
        payload: String,
    },
    Settle {
        call: CallId,
        outcome: Result<String, String>,
    },
    Emit {
        module: Arc<str>,
        event: Arc<str>,
        payload: String,
    },
    SetPalette(Arc<ThemePalette>),
    Barrier(SyncSender<()>),
    Shutdown,
}

#[derive(Clone)]
pub struct HostLink {
    tx: Sender<WorkerMsg>,
}

impl HostLink {
    pub fn settle(&self, call: CallId, outcome: Result<String, String>) -> bool {
        self.tx.send(WorkerMsg::Settle { call, outcome }).is_ok()
    }

    pub fn emit(&self, module: &Arc<str>, event: &Arc<str>, payload: String) -> bool {
        self.tx
            .send(WorkerMsg::Emit {
                module: module.clone(),
                event: event.clone(),
                payload,
            })
            .is_ok()
    }
}

#[derive(Clone)]
pub struct EventSink {
    tx: Sender<WorkerMsg>,
    view: ViewId,
}

impl EventSink {
    pub fn view(&self) -> ViewId {
        self.view
    }

    pub fn send(&self, generation: u64, handler: HandlerId, payload: &JsonValue) -> bool {
        let payload = serde_json::to_string(payload).unwrap_or_else(|_| "null".to_owned());
        self.tx
            .send(WorkerMsg::Event {
                view: self.view,
                generation,
                handler,
                payload,
            })
            .is_ok()
    }
}

pub struct RuntimeConfig {
    pub limits: EngineLimits,
    pub palette: Arc<ThemePalette>,
    pub sources: Arc<dyn ModuleSource>,
    pub host_modules: Vec<HostModule>,
    pub widgets: Arc<NativeWidgetRegistry>,
    pub thread_name: String,
}

impl RuntimeConfig {
    pub fn new(sources: Arc<dyn ModuleSource>) -> Self {
        Self {
            limits: EngineLimits::default(),
            palette: Arc::new(ThemePalette::default()),
            sources,
            host_modules: Vec::new(),
            widgets: Arc::new(NativeWidgetRegistry::new()),
            thread_name: "ardia-shell".to_owned(),
        }
    }

    pub fn memory(source: MemorySource) -> Self {
        Self::new(Arc::new(source))
    }

    pub fn host_module(mut self, module: HostModule) -> Self {
        self.host_modules.push(module);
        self
    }

    pub fn widgets(mut self, widgets: Arc<NativeWidgetRegistry>) -> Self {
        self.widgets = widgets;
        self
    }

    pub fn limits(mut self, limits: EngineLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn palette(mut self, palette: ThemePalette) -> Self {
        self.palette = Arc::new(palette);
        self
    }
}

struct Inner {
    tx: Sender<WorkerMsg>,
    stats: Arc<RuntimeStats>,
    widgets: Arc<NativeWidgetRegistry>,
    host: Arc<HostRegistry>,
    palette: RwLock<Arc<ThemePalette>>,
    next_view: AtomicU64,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerMsg::Shutdown);
    }
}

#[derive(Clone)]
pub struct ShellRuntime {
    inner: Arc<Inner>,
}

impl ShellRuntime {
    pub fn spawn(config: RuntimeConfig) -> Result<Self, ScriptError> {
        Self::spawn_with(config, Arc::new(QuickJsFactory))
    }

    pub fn spawn_with(
        config: RuntimeConfig,
        factory: Arc<dyn EngineFactory>,
    ) -> Result<Self, ScriptError> {
        let host = Arc::new(HostRegistry::new(config.host_modules)?);
        let (tx, rx) = channel();
        let env = EngineEnv {
            limits: config.limits,
            host: host.clone(),
            sources: config.sources,
            widget_names: config
                .widgets
                .names()
                .map(str::to_owned)
                .collect::<Vec<_>>()
                .into(),
            link: HostLink { tx: tx.clone() },
        };
        let stats = Arc::new(RuntimeStats::default());
        let palette = config.palette.clone();
        let worker_stats = stats.clone();
        let thread = std::thread::Builder::new()
            .name(config.thread_name)
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                Worker {
                    env,
                    factory,
                    engine: None,
                    loaded: HashSet::new(),
                    views: HashMap::new(),
                    cache: StyleCache::new(palette),
                    stats: worker_stats,
                    pending_render: BTreeSet::new(),
                    barriers: Vec::new(),
                }
                .run(rx)
            })
            .map_err(|error| {
                ScriptError::internal(format!("could not start the shell worker thread: {error}"))
            })?;
        Ok(Self {
            inner: Arc::new(Inner {
                tx,
                stats,
                widgets: config.widgets,
                host,
                palette: RwLock::new(config.palette),
                next_view: AtomicU64::new(1),
                thread: Mutex::new(Some(thread)),
            }),
        })
    }

    fn send(&self, message: WorkerMsg) -> bool {
        self.inner.tx.send(message).is_ok()
    }

    pub fn stats(&self) -> &RuntimeStats {
        &self.inner.stats
    }

    pub fn widgets(&self) -> &Arc<NativeWidgetRegistry> {
        &self.inner.widgets
    }

    pub fn host(&self) -> &Arc<HostRegistry> {
        &self.inner.host
    }

    pub fn palette(&self) -> Arc<ThemePalette> {
        self.inner.palette.read().clone()
    }

    pub fn set_palette(&self, palette: ThemePalette) {
        let palette = Arc::new(palette);
        *self.inner.palette.write() = palette.clone();
        self.send(WorkerMsg::SetPalette(palette));
    }

    pub fn load_blocking(&self, specifier: &str, timeout: Duration) -> Result<(), ScriptError> {
        let (reply, answer) = sync_channel(1);
        if !self.send(WorkerMsg::Load {
            specifier: specifier.to_owned(),
            reply,
        }) {
            return Err(ScriptError::internal("the shell worker has stopped"));
        }
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(ScriptError::internal(
                "the shell worker did not answer in time",
            ))
        })
    }

    pub fn mount(&self, spec: MountSpec, mailbox: Arc<Mailbox>) -> ViewId {
        let view = self.inner.next_view.fetch_add(1, Ordering::Relaxed);
        self.send(WorkerMsg::Mount {
            view,
            spec,
            mailbox,
        });
        view
    }

    pub fn unmount(&self, view: ViewId) {
        self.send(WorkerMsg::Unmount { view });
    }

    pub fn reload(&self, view: ViewId) {
        self.send(WorkerMsg::Reload { view });
    }

    pub fn dispatch(
        &self,
        view: ViewId,
        generation: u64,
        handler: HandlerId,
        payload: &JsonValue,
    ) -> bool {
        self.event_sink(view).send(generation, handler, payload)
    }

    pub fn event_sink(&self, view: ViewId) -> EventSink {
        EventSink {
            tx: self.inner.tx.clone(),
            view,
        }
    }

    pub fn emitter(&self, module: &str, event: &str) -> Option<HostEmitter> {
        let declared = self
            .inner
            .host
            .get(module)?
            .exports
            .iter()
            .any(|export| export.name == event && matches!(export.kind, HostExportKind::Event));
        declared.then(|| {
            HostEmitter::new(
                module,
                event,
                HostLink {
                    tx: self.inner.tx.clone(),
                },
            )
        })
    }

    pub fn barrier(&self, timeout: Duration) -> bool {
        let (reply, answer) = sync_channel(1);
        self.send(WorkerMsg::Barrier(reply)) && answer.recv_timeout(timeout).is_ok()
    }

    pub fn shutdown(&self, timeout: Duration) -> bool {
        self.send(WorkerMsg::Shutdown);
        let Some(thread) = self.inner.thread.lock().take() else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        thread.join().is_ok()
    }
}

struct ViewRecord {
    spec: MountSpec,
    mailbox: Arc<Mailbox>,
    mounted: bool,
    failed: bool,
}

struct Worker {
    env: EngineEnv,
    factory: Arc<dyn EngineFactory>,
    engine: Option<Box<dyn ScriptEngine>>,
    loaded: HashSet<String>,
    views: HashMap<ViewId, ViewRecord>,
    cache: StyleCache,
    stats: Arc<RuntimeStats>,
    pending_render: BTreeSet<ViewId>,
    barriers: Vec<SyncSender<()>>,
}

impl Worker {
    fn run(mut self, rx: Receiver<WorkerMsg>) {
        while let Ok(first) = rx.recv() {
            let mut running = self.handle(first);
            while running && let Ok(next) = rx.try_recv() {
                running = self.handle(next);
            }
            self.after_turn();
            for barrier in self.barriers.drain(..) {
                let _ = barrier.send(());
            }
            if !running {
                break;
            }
        }
    }

    fn engine(&mut self) -> Result<&mut Box<dyn ScriptEngine>, ScriptError> {
        if self.engine.is_none() {
            let engine = self.factory.create(self.env.clone())?;
            self.stats.engine_starts.fetch_add(1, Ordering::Relaxed);
            self.loaded.clear();
            for record in self.views.values_mut() {
                record.mounted = false;
            }
            self.engine = Some(engine);
        }
        self.engine
            .as_mut()
            .ok_or_else(|| ScriptError::internal("the script engine is unavailable"))
    }

    fn ensure_loaded(&mut self, specifier: &str) -> Result<(), ScriptError> {
        if self.loaded.contains(specifier) {
            return Ok(());
        }
        self.engine()?.load(specifier)?;
        self.loaded.insert(specifier.to_owned());
        Ok(())
    }

    fn handle(&mut self, message: WorkerMsg) -> bool {
        match message {
            WorkerMsg::Load { specifier, reply } => {
                let outcome = self.ensure_loaded(&specifier);
                self.check_poison(outcome.as_ref().err());
                let _ = reply.send(outcome);
            }
            WorkerMsg::Mount {
                view,
                spec,
                mailbox,
            } => {
                self.views.insert(
                    view,
                    ViewRecord {
                        spec,
                        mailbox,
                        mounted: false,
                        failed: false,
                    },
                );
                self.mount_view(view);
            }
            WorkerMsg::Unmount { view } => {
                if self
                    .views
                    .remove(&view)
                    .is_some_and(|record| record.mounted)
                    && let Some(engine) = self.engine.as_mut()
                {
                    engine.unmount(view);
                }
                self.pending_render.remove(&view);
            }
            WorkerMsg::Reload { view } => {
                if self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.is_poisoned())
                {
                    self.engine = None;
                }
                if let Some(record) = self.views.get_mut(&view) {
                    record.failed = false;
                }
                self.mount_view(view);
            }
            WorkerMsg::Event {
                view,
                generation,
                handler,
                payload,
            } => {
                self.stats.events.fetch_add(1, Ordering::Relaxed);
                let live = self
                    .views
                    .get(&view)
                    .is_some_and(|record| record.mounted && !record.failed);
                if live && let Some(engine) = self.engine.as_mut() {
                    let outcome = engine.dispatch(view, generation, handler, &payload);
                    if let Err(error) = outcome {
                        self.fail_view(view, error);
                    }
                }
            }
            WorkerMsg::Settle { call, outcome } => {
                if let Some(engine) = self.engine.as_mut()
                    && let Err(error) = engine.settle(call, outcome)
                {
                    self.fail_all(error);
                }
            }
            WorkerMsg::Emit {
                module,
                event,
                payload,
            } => {
                if let Some(engine) = self.engine.as_mut()
                    && let Err(error) = engine.emit(&module, &event, &payload)
                {
                    self.fail_all(error);
                }
            }
            WorkerMsg::SetPalette(palette) => {
                self.cache.set_palette(palette);
                let live: Vec<ViewId> = self
                    .views
                    .iter()
                    .filter(|(_, record)| record.mounted && !record.failed)
                    .map(|(view, _)| *view)
                    .collect();
                self.pending_render.extend(live);
            }
            WorkerMsg::Barrier(reply) => self.barriers.push(reply),
            WorkerMsg::Shutdown => return false,
        }
        true
    }

    fn mount_view(&mut self, view: ViewId) {
        let Some(record) = self.views.get(&view) else {
            return;
        };
        let spec = record.spec.clone();
        let was_mounted = record.mounted;
        let outcome = (|| {
            self.ensure_loaded(&spec.specifier)?;
            let engine = self.engine()?;
            if was_mounted {
                engine.unmount(view);
            }
            let props = serde_json::to_string(&spec.props).unwrap_or_else(|_| "{}".to_owned());
            engine.mount(view, &spec.specifier, &spec.export, &props)
        })();
        match outcome {
            Ok(()) => {
                if let Some(record) = self.views.get_mut(&view) {
                    record.mounted = true;
                    record.failed = false;
                }
                self.pending_render.insert(view);
            }
            Err(error) => self.fail_view(view, error),
        }
    }

    fn after_turn(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            match engine.take_dirty() {
                Ok(dirty) => self.pending_render.extend(dirty),
                Err(error) => self.fail_all(error),
            }
        }
        let pending = std::mem::take(&mut self.pending_render);
        for view in pending {
            self.render_commit(view);
        }
        if let Some(engine) = self.engine.as_mut() {
            let _ = engine.take_dirty();
        }
    }

    fn render_commit(&mut self, view: ViewId) {
        let Some(record) = self.views.get(&view) else {
            return;
        };
        if !record.mounted || record.failed {
            return;
        }
        let max_nodes = self.env.limits.max_nodes;
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let started = Instant::now();
        let rendered = engine.render(view);
        self.stats
            .js_renders
            .store(engine.render_calls(), Ordering::Release);
        let js_done = started.elapsed();
        let output = match rendered {
            Ok(output) => output,
            Err(error) => {
                self.fail_view(view, error);
                return;
            }
        };
        let snapshot = match Snapshot::from_wire(&output.wire, &mut self.cache, max_nodes) {
            Ok(snapshot) => snapshot,
            Err(message) => {
                self.fail_view(view, ScriptError::new(ErrorKind::Internal, message));
                return;
            }
        };
        let total = started.elapsed();
        store_duration(&self.stats.last_js_render_ns, js_done);
        store_duration(&self.stats.last_snapshot_ns, total.saturating_sub(js_done));
        store_duration(&self.stats.last_invalidation_ns, total);
        self.stats.commits.fetch_add(1, Ordering::Release);
        if let Some(record) = self.views.get(&view) {
            record.mailbox.post(ViewUpdate::Live(Arc::new(snapshot)));
        }
    }

    fn fail_view(&mut self, view: ViewId, error: ScriptError) {
        self.stats.failures.fetch_add(1, Ordering::Relaxed);
        let poisoned = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.is_poisoned());
        if let Some(record) = self.views.get_mut(&view) {
            record.failed = true;
            record
                .mailbox
                .post(ViewUpdate::Failed(Arc::new(ViewFailure {
                    view,
                    error: error.clone(),
                })));
        }
        if poisoned {
            self.restart_after(error);
        }
    }

    fn fail_all(&mut self, error: ScriptError) {
        let views: Vec<ViewId> = self.views.keys().copied().collect();
        for view in views {
            if self.views.get(&view).is_some_and(|record| !record.failed) {
                self.fail_view(view, error.clone());
            }
        }
        self.check_poison(Some(&error));
    }

    fn check_poison(&mut self, error: Option<&ScriptError>) {
        if let Some(error) = error
            && self
                .engine
                .as_ref()
                .is_some_and(|engine| engine.is_poisoned())
        {
            self.restart_after(error.clone());
        }
    }

    fn restart_after(&mut self, error: ScriptError) {
        self.engine = None;
        self.loaded.clear();
        self.pending_render.clear();
        for (view, record) in self.views.iter_mut() {
            record.mounted = false;
            if !record.failed {
                record.failed = true;
                record
                    .mailbox
                    .post(ViewUpdate::Failed(Arc::new(ViewFailure {
                        view: *view,
                        error: ScriptError {
                            kind: error.kind,
                            message: format!("the shell runtime restarted: {}", error.message),
                            stack: None,
                        },
                    })));
            }
        }
    }
}

fn store_duration(slot: &AtomicU64, duration: Duration) {
    slot.store(
        u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX),
        Ordering::Release,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[test]
    fn mailbox_keeps_the_latest_update_and_wakes_the_ui_pump() {
        let (waker, mut wakes) = futures::channel::mpsc::unbounded();
        let mailbox = Mailbox::new(Some(waker));
        mailbox.post(ViewUpdate::Live(Arc::new(Snapshot::empty(1))));
        mailbox.post(ViewUpdate::Live(Arc::new(Snapshot::empty(2))));
        assert_eq!(mailbox.posts(), 2);
        assert!(futures::executor::block_on(wakes.next()).is_some());
        match mailbox.take() {
            Some(ViewUpdate::Live(snapshot)) => assert_eq!(snapshot.generation, 2),
            _ => panic!("the latest snapshot is kept"),
        }
        assert!(mailbox.take().is_none());
    }

    #[test]
    fn a_worker_without_views_answers_barriers_and_shuts_down() {
        let runtime = ShellRuntime::spawn(RuntimeConfig::memory(MemorySource::new())).unwrap();
        assert!(runtime.barrier(Duration::from_secs(30)));
        let error = runtime
            .load_blocking("missing.js", Duration::from_secs(30))
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Link, "{}", error.message);
        assert!(runtime.shutdown(Duration::from_secs(30)));
        assert!(!runtime.barrier(Duration::from_millis(50)));
    }
}
