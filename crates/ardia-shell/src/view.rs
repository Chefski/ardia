use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    AnyElement, Context, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, px,
};
use serde_json::json;

use crate::engine::{ErrorKind, ViewId};
use crate::materialize::{MaterializeStats, Materializer, modifiers_payload};
use crate::runtime::{Mailbox, MountSpec, ShellRuntime, ViewFailure, ViewUpdate};
use crate::snapshot::Snapshot;

#[derive(Clone, Debug)]
pub enum ViewState {
    Loading,
    Live(Arc<Snapshot>),
    Failed(Arc<ViewFailure>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewMetrics {
    pub gpui_renders: u64,
    pub commits_applied: u64,
    pub last_materialize: Duration,
    pub last_materialize_stats: MaterializeStats,
}

pub struct ShellView {
    runtime: ShellRuntime,
    view: ViewId,
    spec: MountSpec,
    mailbox: Arc<Mailbox>,
    state: ViewState,
    reloading: bool,
    focus: FocusHandle,
    metrics: ViewMetrics,
    _pump: Task<()>,
}

impl ShellView {
    pub fn new(runtime: ShellRuntime, spec: MountSpec, cx: &mut Context<Self>) -> Self {
        let (waker, mut wakes) = futures::channel::mpsc::unbounded();
        let pump = cx.spawn(async move |this, cx| {
            while wakes.next().await.is_some() {
                if this.update(cx, |view, cx| view.apply(cx)).is_err() {
                    break;
                }
            }
        });
        Self::build(runtime, spec, Some(waker), pump, cx)
    }

    pub fn manual(runtime: ShellRuntime, spec: MountSpec, cx: &mut Context<Self>) -> Self {
        Self::build(runtime, spec, None, Task::ready(()), cx)
    }

    fn build(
        runtime: ShellRuntime,
        spec: MountSpec,
        waker: Option<futures::channel::mpsc::UnboundedSender<()>>,
        pump: Task<()>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mailbox = Arc::new(Mailbox::new(waker));
        let view = runtime.mount(spec.clone(), mailbox.clone());
        Self {
            runtime,
            view,
            spec,
            mailbox,
            state: ViewState::Loading,
            reloading: false,
            focus: cx.focus_handle(),
            metrics: ViewMetrics::default(),
            _pump: pump,
        }
    }

    pub fn view_id(&self) -> ViewId {
        self.view
    }

    pub fn spec(&self) -> &MountSpec {
        &self.spec
    }

    pub fn runtime(&self) -> &ShellRuntime {
        &self.runtime
    }

    pub fn state(&self) -> &ViewState {
        &self.state
    }

    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        match &self.state {
            ViewState::Live(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&Arc<ViewFailure>> {
        match &self.state {
            ViewState::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    pub fn metrics(&self) -> ViewMetrics {
        self.metrics
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(update) = self.mailbox.take() else {
            return false;
        };
        self.state = match update {
            ViewUpdate::Live(snapshot) => ViewState::Live(snapshot),
            ViewUpdate::Failed(failure) => ViewState::Failed(failure),
        };
        self.reloading = false;
        self.metrics.commits_applied += 1;
        cx.notify();
        true
    }

    pub fn flush(&mut self, timeout: Duration, cx: &mut Context<Self>) -> bool {
        let answered = self.runtime.barrier(timeout);
        self.apply(cx);
        answered
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.reloading = true;
        self.runtime.reload(self.view);
        cx.notify();
    }

    fn dispatch_key(&self, event: &KeyDownEvent) {
        let ViewState::Live(snapshot) = &self.state else {
            return;
        };
        if snapshot.key_handlers.is_empty() {
            return;
        }
        let sink = self.runtime.event_sink(self.view);
        let payload = json!({
            "key": event.keystroke.key,
            "keyChar": event.keystroke.key_char,
            "held": event.is_held,
            "modifiers": modifiers_payload(event.keystroke.modifiers),
        });
        for handler in &snapshot.key_handlers {
            sink.send(snapshot.generation, *handler, &payload);
        }
    }

    fn render_live(
        &mut self,
        snapshot: &Arc<Snapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let started = Instant::now();
        let palette = self.runtime.palette();
        let sink = self.runtime.event_sink(self.view);
        let materializer = Materializer {
            snapshot,
            widgets: self.runtime.widgets(),
            palette: &palette,
            sink: &sink,
        };
        let (element, stats) = materializer.build(window, cx);
        self.metrics.last_materialize = started.elapsed();
        self.metrics.last_materialize_stats = stats;
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| this.dispatch_key(event)))
            .child(element)
            .into_any_element()
    }

    fn render_failure(&self, failure: &ViewFailure, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.runtime.palette();
        let color = |name: &str, fallback: Hsla| palette.get(name).unwrap_or(fallback);
        let danger = color("danger", gpui::red());
        let surface = color("surface", gpui::black());
        let foreground = color("foreground", gpui::white());
        let muted = color("muted", gpui::white().opacity(0.6));
        let border = color("border", gpui::white().opacity(0.2));
        let error = &failure.error;
        let mut details = error.message.clone();
        if let Some(stack) = error
            .stack
            .as_ref()
            .filter(|stack| !stack.trim().is_empty())
        {
            details.push('\n');
            details.push_str(stack.trim_end());
        }
        let hint = match error.kind {
            ErrorKind::Timeout => {
                "The view kept the script busy past its turn budget. Fix the loop, then reload."
            }
            ErrorKind::OutOfMemory => {
                "The script used more memory than its heap limit. Reload starts a fresh runtime."
            }
            ErrorKind::Syntax | ErrorKind::Link => "Fix the module source, then reload.",
            ErrorKind::Exception | ErrorKind::Internal => {
                "The view threw while running. Reload to try again."
            }
        };
        let label = if self.reloading {
            "Reloading…"
        } else {
            "Reload"
        };
        div()
            .size_full()
            .p(px(12.0))
            .child(
                div()
                    .id(SharedString::from(format!("shell-error-{}", self.view)))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(12.0))
                    .rounded(px(8.0))
                    .bg(surface)
                    .border_1()
                    .border_color(danger)
                    .text_color(foreground)
                    .overflow_y_scroll()
                    .max_h_full()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(danger)
                            .child(SharedString::new_static(error.kind.title())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::new_static(hint)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .p(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(border)
                            .child(SharedString::from(details)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("shell-reload-{}", self.view)))
                            .debug_selector(|| "shell-reload".to_owned())
                            .flex()
                            .justify_center()
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(danger)
                            .text_color(surface)
                            .text_xs()
                            .cursor_pointer()
                            .child(SharedString::new_static(label))
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Drop for ShellView {
    fn drop(&mut self) {
        self.runtime.unmount(self.view);
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.metrics.gpui_renders += 1;
        match self.state.clone() {
            ViewState::Loading => div().size_full().into_any_element(),
            ViewState::Live(snapshot) => self.render_live(&snapshot, window, cx),
            ViewState::Failed(failure) => self.render_failure(&failure, cx),
        }
    }
}
