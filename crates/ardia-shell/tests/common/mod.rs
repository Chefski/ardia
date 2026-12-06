#![allow(dead_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_shell::{
    ErrorKind, HandlerId, MemorySource, MountSpec, NodeKind, RuntimeConfig, ShellRuntime,
    ShellView, Snapshot,
};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point};

pub const TIMEOUT: Duration = Duration::from_secs(30);

pub fn sources(files: &[(&str, &str)]) -> MemorySource {
    let source = MemorySource::new();
    for (path, code) in files {
        source.insert(*path, *code);
    }
    source
}

pub fn config(files: &[(&str, &str)]) -> RuntimeConfig {
    RuntimeConfig::memory(sources(files))
}

pub fn spawn(config: RuntimeConfig) -> ShellRuntime {
    ShellRuntime::spawn(config).expect("the shell runtime starts")
}

pub fn open(
    cx: &mut TestAppContext,
    runtime: &ShellRuntime,
    spec: MountSpec,
) -> (Entity<ShellView>, VisualTestContext) {
    let runtime = runtime.clone();
    let (view, visual) = cx.add_window_view(move |_, cx| ShellView::manual(runtime, spec, cx));
    let mut visual = visual.clone();
    settle(&view, &mut visual);
    (view, visual)
}

pub fn settle(view: &Entity<ShellView>, cx: &mut VisualTestContext) {
    let answered = view.update(cx, |view, cx| view.flush(TIMEOUT, cx));
    assert!(answered, "the shell worker answered the barrier");
    cx.run_until_parked();
}

pub fn snapshot(view: &Entity<ShellView>, cx: &mut VisualTestContext) -> Option<Arc<Snapshot>> {
    view.read_with(cx, |view, _| view.snapshot().cloned())
}

pub fn texts(snapshot: &Snapshot) -> Vec<String> {
    snapshot
        .nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Text(text) => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

pub fn view_texts(view: &Entity<ShellView>, cx: &mut VisualTestContext) -> Vec<String> {
    snapshot(view, cx)
        .map(|snapshot| texts(&snapshot))
        .unwrap_or_default()
}

pub fn failure(
    view: &Entity<ShellView>,
    cx: &mut VisualTestContext,
) -> Option<(ErrorKind, String)> {
    view.read_with(cx, |view, _| {
        view.failure()
            .map(|failure| (failure.error.kind, failure.error.message.clone()))
    })
}

pub fn wait_for(
    view: &Entity<ShellView>,
    cx: &mut VisualTestContext,
    what: &str,
    predicate: impl Fn(&ShellView) -> bool,
) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        settle(view, cx);
        if view.read_with(cx, |view, _| predicate(view)) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn wait_for_text(view: &Entity<ShellView>, cx: &mut VisualTestContext, text: &str) {
    wait_for(view, cx, text, |view| {
        view.snapshot()
            .is_some_and(|snapshot| texts(snapshot).iter().any(|item| item == text))
    });
}

pub fn click_handler(snapshot: &Snapshot) -> Option<HandlerId> {
    snapshot.nodes.iter().find_map(|node| node.handlers.click)
}

pub fn view_id(view: &Entity<ShellView>, cx: &mut VisualTestContext) -> u64 {
    view.read_with(cx, |view, _| view.view_id())
}

pub fn click_center(cx: &mut VisualTestContext) {
    let size = cx.update(|window, _| window.viewport_size());
    cx.simulate_click(
        point(size.width / 2.0, size.height / 2.0),
        Modifiers::none(),
    );
}
