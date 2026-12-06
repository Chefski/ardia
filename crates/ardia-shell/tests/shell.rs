mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ardia_shell::ShellView;
use ardia_shell::{
    ErrorKind, HostModule, MountSpec, NativeWidget, NativeWidgetRegistry, NodeKind, Signature,
    ThemePalette, WidgetContext, WidgetEmitter, generate_dts,
};
use common::*;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestAppContext, Window, div,
};
use parking_lot::Mutex;
use serde_json::json;

const COUNTER: &str = r#"
import { View, v_flex, div, text } from "ardia/ui";
export default class Counter extends View {
  count = 0;
  render(cx) {
    return v_flex().size_full().gap(8).p(12).bg("surface")
      .child(text(`count ${this.count}`).text_color("foreground").text_sm())
      .child(div().class("flex-1 cursor-pointer hover:bg-surface-hover").onClick(() => { this.count += 1; cx.notify(); }));
  }
}
"#;

#[gpui::test]
fn fluent_class_view_updates_through_notify_after_a_real_click(app: &mut TestAppContext) {
    let runtime = spawn(config(&[("counter.js", COUNTER)]));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("counter.js"));
    assert_eq!(view_texts(&view, &mut cx), vec!["count 0"]);
    let renders_before = runtime.stats().js_renders();
    click_center(&mut cx);
    wait_for_text(&view, &mut cx, "count 1");
    assert_eq!(runtime.stats().js_renders(), renders_before + 1);
    let snapshot = snapshot(&view, &mut cx).unwrap();
    let root_style = snapshot.style(&snapshot.nodes[0]).expect("root style");
    assert!(root_style.unknown.is_empty(), "{:?}", root_style.unknown);
    assert!(root_style.base.background.is_some());
}

const APP_TSX: &str = r#"
import { Button } from "./components/button";
import type { ViewContext } from "ardia/ui";
interface Props { start: number }
export default function App(props: Props, cx: ViewContext<Props>) {
  const [n, setN] = cx.useState<number>(props.start);
  return (
    <div class="flex flex-col gap-2 p-4">
      <text class="text-foreground">{`n=${n}`}</text>
      <>
        <Button label="inc" onPress={() => setN((value: number) => value + 1)} />
      </>
    </div>
  );
}
"#;

const BUTTON_TSX: &str = r#"
export function Button(props: { label: string; onPress: () => void }) {
  return <div class="px-2 py-1 rounded-md bg-accent cursor-pointer" onClick={props.onPress}>{props.label}</div>;
}
"#;

#[gpui::test]
fn tsx_function_components_hooks_and_relative_imports(app: &mut TestAppContext) {
    let runtime = spawn(config(&[
        ("main.tsx", APP_TSX),
        ("components/button.tsx", BUTTON_TSX),
    ]));
    let (view, mut cx) = open(
        app,
        &runtime,
        MountSpec::new("main.tsx").props(json!({ "start": 41 })),
    );
    assert_eq!(view_texts(&view, &mut cx), vec!["n=41", "inc"]);
    let snapshot = snapshot(&view, &mut cx).unwrap();
    let handler = click_handler(&snapshot).expect("the button has a click handler");
    let id = view_id(&view, &mut cx);
    assert!(runtime.dispatch(id, snapshot.generation, handler, &json!({ "x": 1, "y": 2 })));
    wait_for_text(&view, &mut cx, "n=42");
    let stale = runtime.dispatch(id, snapshot.generation, handler, &json!({}));
    assert!(stale, "the message is accepted");
    settle(&view, &mut cx);
    assert_eq!(
        view_texts(&view, &mut cx),
        vec!["n=42", "inc"],
        "stale generations are ignored"
    );
}

#[gpui::test]
fn a_handler_without_notify_commits_nothing(app: &mut TestAppContext) {
    let source = r#"
import { div } from "ardia/ui";
let hits = 0;
export default function Quiet() { return div().child(`hits ${hits}`).onClick(() => { hits += 1; }); }
"#;
    let runtime = spawn(config(&[("quiet.js", source)]));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("quiet.js"));
    let commits = runtime.stats().commits();
    let snapshot = snapshot(&view, &mut cx).unwrap();
    let handler = click_handler(&snapshot).unwrap();
    runtime.dispatch(
        view_id(&view, &mut cx),
        snapshot.generation,
        handler,
        &json!({}),
    );
    settle(&view, &mut cx);
    assert_eq!(runtime.stats().commits(), commits);
    assert_eq!(view_texts(&view, &mut cx), vec!["hits 0"]);
}

fn test_module() -> HostModule {
    HostModule::new("ardia/test")
        .doc("A host module used by the ardia-shell tests.")
        .sync_fn(
            "add",
            Signature::new()
                .param("a", "number")
                .param("b", "number")
                .returns("number"),
            |args| {
                let sum: f64 = args.iter().filter_map(|value| value.as_f64()).sum();
                Ok(json!(sum))
            },
        )
        .async_fn(
            "later",
            Signature::new().param("value", "string").returns("string"),
            |args, responder| {
                let value = args
                    .first()
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_owned();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(5));
                    responder.resolve(json!(format!("later:{value}")));
                });
            },
        )
        .async_fn(
            "refuse",
            Signature::new().returns("never"),
            |_, responder| responder.reject("denied by host"),
        )
        .event("tick", "number")
        .with_doc("tick", "Fires whenever the host ticks.")
}

const HOST_APP: &str = r#"
import { add, later, refuse, tick } from "ardia/test";
import { div, text } from "ardia/ui";
export default function App(props, cx) {
  const [value, setValue] = cx.useState("idle");
  const [refused, setRefused] = cx.useState("no");
  const [ticks, setTicks] = cx.useState(0);
  const started = cx.useRef(false);
  if (!started.current) {
    started.current = true;
    later("x").then(setValue);
    refuse().catch((error) => setRefused(error.message));
    tick.on((n) => setTicks(n));
  }
  return div()
    .child(text(`sum ${add(2, 3)}`))
    .child(text(`value ${value}`))
    .child(text(`refused ${refused}`))
    .child(text(`ticks ${ticks}`));
}
"#;

#[gpui::test]
fn host_modules_answer_sync_async_and_events(app: &mut TestAppContext) {
    let runtime = spawn(config(&[("host.js", HOST_APP)]).host_module(test_module()));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("host.js"));
    assert!(view_texts(&view, &mut cx).contains(&"sum 5".to_owned()));
    wait_for_text(&view, &mut cx, "value later:x");
    wait_for_text(&view, &mut cx, "refused denied by host");
    let emitter = runtime
        .emitter("ardia/test", "tick")
        .expect("tick is an event");
    assert!(runtime.emitter("ardia/test", "add").is_none());
    assert!(emitter.emit(&json!(7)));
    wait_for_text(&view, &mut cx, "ticks 7");
}

#[gpui::test]
fn misspelled_host_imports_fail_at_link_time(app: &mut TestAppContext) {
    let source = r#"import { ad } from "ardia/test"; export default () => null;"#;
    let missing = r#"import { x } from "./nowhere"; export default () => null;"#;
    let broken = "export default function App( { return <div> }";
    let runtime = spawn(
        config(&[
            ("typo.js", source),
            ("missing.js", missing),
            ("broken.tsx", broken),
        ])
        .host_module(test_module()),
    );
    let (view, mut cx) = open(app, &runtime, MountSpec::new("typo.js"));
    let (kind, message) = failure(&view, &mut cx).expect("the view failed to load");
    assert_eq!(kind, ErrorKind::Link, "{message}");
    assert!(message.contains("ad"), "{message}");
    let error = runtime.load_blocking("missing.js", TIMEOUT).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Link, "{}", error.message);
    let error = runtime.load_blocking("broken.tsx", TIMEOUT).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Syntax, "{}", error.message);
    assert!(error.message.contains("broken.tsx"), "{}", error.message);
}

struct Badge {
    renders: Arc<AtomicUsize>,
    emitter: Arc<Mutex<Option<WidgetEmitter>>>,
}

impl NativeWidget for Badge {
    fn props_type(&self) -> &str {
        "{ label: string }"
    }

    fn events(&self) -> &[(&'static str, &'static str)] {
        &[("press", "{ times: number }")]
    }

    fn doc(&self) -> Option<&str> {
        Some("A test badge.")
    }

    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        self.renders.fetch_add(1, Ordering::SeqCst);
        *self.emitter.lock() = Some(cx.emitter.clone());
        div()
            .id(cx.id.clone())
            .child(cx.prop_str("label").unwrap_or("").to_owned())
            .into_any_element()
    }
}

const WIDGET_APP: &str = r#"
import { Badge } from "ardia/widgets";
export default function App(props: {}, cx: any) {
  const [times, setTimes] = cx.useState(0);
  return (
    <div class="flex gap-2">
      <text>{`times ${times}`}</text>
      <Badge label="hi" class="p-1" onPress={(payload: { times: number }) => setTimes(payload.times)} />
      <widget name="Missing" />
    </div>
  );
}
"#;

#[gpui::test]
fn native_widgets_render_and_emit_events(app: &mut TestAppContext) {
    let renders = Arc::new(AtomicUsize::new(0));
    let emitter = Arc::new(Mutex::new(None));
    let mut widgets = NativeWidgetRegistry::new();
    widgets
        .register(
            "Badge",
            Arc::new(Badge {
                renders: renders.clone(),
                emitter: emitter.clone(),
            }),
        )
        .unwrap();
    assert!(
        widgets
            .register(
                "badge",
                Arc::new(Badge {
                    renders: renders.clone(),
                    emitter: emitter.clone()
                })
            )
            .is_err()
    );
    let runtime = spawn(config(&[("widgets.tsx", WIDGET_APP)]).widgets(Arc::new(widgets)));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("widgets.tsx"));
    let snapshot = snapshot(&view, &mut cx).unwrap();
    let widget = snapshot
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Widget(widget) if widget.name.as_ref() == "Badge" => Some(widget.clone()),
            _ => None,
        })
        .expect("a Badge node");
    assert_eq!(widget.props, json!({ "label": "hi" }));
    assert!(
        renders.load(Ordering::SeqCst) > 0,
        "the native widget rendered"
    );
    let emitter = emitter
        .lock()
        .clone()
        .expect("the widget captured its emitter");
    assert!(emitter.listens("press"));
    assert!(emitter.emit("press", &json!({ "times": 3 })));
    wait_for_text(&view, &mut cx, "times 3");
}

#[gpui::test]
fn palette_changes_restyle_live_views(app: &mut TestAppContext) {
    let source = r#"import { div } from "ardia/ui"; export default () => div().class("bg-surface size-full");"#;
    let runtime = spawn(config(&[("palette.js", source)]));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("palette.js"));
    let before = snapshot(&view, &mut cx).unwrap();
    let dark = before
        .style(&before.nodes[0])
        .unwrap()
        .base
        .background
        .clone();
    runtime.set_palette(ThemePalette::light());
    settle(&view, &mut cx);
    let after = snapshot(&view, &mut cx).unwrap();
    let light = after
        .style(&after.nodes[0])
        .unwrap()
        .base
        .background
        .clone();
    assert_ne!(dark, light);
    assert_eq!(
        light,
        Some(ThemePalette::light().get("surface").unwrap().into())
    );
}

struct Holder {
    child: Option<Entity<ShellView>>,
}

impl Render for Holder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().size_full();
        if let Some(child) = &self.child {
            root = root.child(child.clone());
        }
        root
    }
}

#[gpui::test]
fn dropping_the_view_unmounts_it(app: &mut TestAppContext) {
    let runtime = spawn(config(&[("counter.js", COUNTER)]));
    let mounted = runtime.clone();
    let (holder, cx) = app.add_window_view(move |_, cx| Holder {
        child: Some(cx.new(|cx| ShellView::manual(mounted, MountSpec::new("counter.js"), cx))),
    });
    let mut cx = cx.clone();
    let view = holder.read_with(&cx, |holder, _| holder.child.clone().unwrap());
    settle(&view, &mut cx);
    let id = view_id(&view, &mut cx);
    let generation = snapshot(&view, &mut cx).unwrap().generation;
    let weak = view.downgrade();
    drop(view);
    holder.update(&mut cx, |holder, cx| {
        holder.child = None;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        weak.upgrade().is_none(),
        "the ShellView entity was released"
    );
    assert!(runtime.barrier(TIMEOUT));
    let commits = runtime.stats().commits();
    assert!(runtime.dispatch(id, generation, 0, &json!({})));
    assert!(runtime.barrier(TIMEOUT));
    assert_eq!(
        runtime.stats().commits(),
        commits,
        "an unmounted view never renders again"
    );
}

#[gpui::test]
fn every_fluent_and_element_method_is_callable(app: &mut TestAppContext) {
    let names: Vec<&str> = ardia_shell::ui_runtime::FLUENT_METHODS
        .iter()
        .map(|method| method.name)
        .chain(
            ardia_shell::ui_runtime::ELEMENT_METHODS
                .iter()
                .map(|(name, _)| *name),
        )
        .collect();
    let source = format!(
        "import {{ div, text }} from \"ardia/ui\";\nconst names = {};\nexport default () => text(names.filter((name) => typeof div()[name] !== \"function\").join(\",\") || \"all callable\");",
        serde_json::to_string(&names).unwrap()
    );
    let runtime = spawn(config(&[("methods.js", source.as_str())]));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("methods.js"));
    assert_eq!(view_texts(&view, &mut cx), vec!["all callable"]);
}

#[test]
fn generated_dts_covers_ui_jsx_widgets_and_host_modules() {
    let mut widgets = NativeWidgetRegistry::new();
    widgets
        .register(
            "Badge",
            Arc::new(Badge {
                renders: Arc::default(),
                emitter: Arc::default(),
            }),
        )
        .unwrap();
    let dts = generate_dts(&[test_module()], &widgets, &ThemePalette::dark());
    for needle in [
        "declare module \"ardia/ui\" {",
        "declare module \"ardia/ui/jsx-runtime\" {",
        "declare module \"ardia/widgets\" {",
        "declare module \"ardia/test\" {",
        "export type ThemeToken = ",
        "\"surface\"",
        "export type StyleToken = ",
        "v_flex(): Element;",
        "gap(value: Length): this;",
        "bg(value: Color): this;",
        "size_full(): this;",
        "onClick(handler: Handler<ClickPayload>): this;",
        "interface IntrinsicElements",
        "export function Badge(props: Omit<EventProps, \"children\"> & ({ label: string }) & { onPress?: Handler<{ times: number }>; }): Element;",
        "export function add(a: number, b: number): number;",
        "export function later(value: string): Promise<string>;",
        "export const tick: { on(callback: (payload: number) => void): () => void };",
        "/** Fires whenever the host ticks. */",
    ] {
        assert!(dts.contains(needle), "missing {needle:?} in\n{dts}");
    }
    for method in ardia_shell::ui_runtime::FLUENT_METHODS {
        assert!(
            dts.contains(&format!("    {}(", method.name)),
            "{} is undocumented",
            method.name
        );
    }
}
