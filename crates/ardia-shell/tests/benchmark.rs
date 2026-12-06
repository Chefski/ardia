mod common;

use std::time::{Duration, Instant};

use ardia_shell::{Materializer, MountSpec};
use common::*;
use gpui::TestAppContext;
use serde_json::json;

const GRID: &str = r#"
import { View, v_flex, div } from "ardia/ui";
const ROW = "flex flex-row items-center gap-2 px-3 py-1 rounded-md bg-surface border border-subtle text-sm";
const CELL = "flex-1 truncate px-2 py-1 rounded-sm text-foreground bg-elevated cursor-pointer hover:bg-surface-hover";
export default class Grid extends View {
  tick = 0;
  render(cx) {
    const rows = [];
    for (let row = 0; row < 40; row++) {
      const cells = [];
      for (let column = 0; column < 5; column++) cells.push(div().class(CELL).child(`r${row}c${column}:${this.tick}`));
      rows.push(div().class(ROW).children(cells));
    }
    return v_flex()
      .class("size-full gap-1 p-2 bg-background overflow-hidden text-foreground font-normal leading-normal")
      .child(div().class("text-lg font-bold text-foreground px-2 py-1 rounded-md bg-surface border border-subtle").child(`tick ${this.tick}`))
      .children(rows)
      .onClick(() => { this.tick += 1; cx.notify(); });
  }
}
"#;

const SAMPLES: usize = 50;

fn summary(label: &str, mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95 / 100).min(samples.len() - 1)];
    let best = samples[0];
    eprintln!(
        "benchmark: {label}: median {:.3} ms, p95 {:.3} ms, best {:.3} ms over {} samples",
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        best.as_secs_f64() * 1e3,
        samples.len()
    );
    median
}

#[gpui::test]
fn benchmark_grid_443_nodes(app: &mut TestAppContext) {
    let runtime = spawn(config(&[("grid.js", GRID)]));
    let (view, mut cx) = open(app, &runtime, MountSpec::new("grid.js"));
    let first = snapshot(&view, &mut cx).expect("the grid rendered");
    assert_eq!(first.nodes.len(), 443, "40x5 grid plus header and root");
    let style_ops: usize = first
        .nodes
        .iter()
        .filter_map(|node| first.style(node))
        .map(|style| style.applied as usize)
        .sum();
    eprintln!(
        "benchmark: grid has {} nodes, {} interned styles, {} style ops",
        first.nodes.len(),
        first.styles.len(),
        style_ops
    );
    let id = view_id(&view, &mut cx);
    let handler = click_handler(&first).expect("root click handler");

    let mut invalidation = Vec::with_capacity(SAMPLES);
    let mut worker_side = Vec::with_capacity(SAMPLES);
    let mut js_only = Vec::with_capacity(SAMPLES);
    for round in 0..SAMPLES {
        let generation = snapshot(&view, &mut cx).unwrap().generation;
        let started = Instant::now();
        assert!(runtime.dispatch(id, generation, handler, &json!({})));
        assert!(runtime.barrier(TIMEOUT));
        invalidation.push(started.elapsed());
        worker_side.push(runtime.stats().last_invalidation());
        js_only.push(runtime.stats().last_js_render());
        settle(&view, &mut cx);
        assert!(
            view_texts(&view, &mut cx).contains(&format!("tick {}", round + 1)),
            "round {round} committed"
        );
    }
    let invalidation_median = summary(
        "(A) script -> Snapshot invalidation, end to end",
        invalidation,
    );
    let worker_median = summary(
        "(A) script -> Snapshot invalidation, worker render + snapshot build",
        worker_side,
    );
    summary("(A) of which JS render + flatten", js_only);

    let snapshot = snapshot(&view, &mut cx).unwrap();
    let palette = runtime.palette();
    let sink = runtime.event_sink(id);
    let materialize = cx.update(|window, app| {
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let started = Instant::now();
            let (element, stats) = Materializer {
                snapshot: &snapshot,
                widgets: runtime.widgets(),
                palette: &palette,
                sink: &sink,
            }
            .build(window, app);
            samples.push(started.elapsed());
            assert_eq!(stats.elements, 443);
            drop(element);
        }
        samples
    });
    let materialize_median = summary("(B) Snapshot -> GPUI elements materialization", materialize);
    let js_before = runtime.stats().js_renders();
    let gpui_before = view.read_with(&cx, |view, _| view.metrics().gpui_renders);
    let mut frames = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        view.update(&mut cx, |_, cx| cx.notify());
        cx.run_until_parked();
        frames.push(started.elapsed());
    }
    summary(
        "(C) cached repaint frame: materialize + layout + prepaint + paint",
        frames,
    );
    assert!(runtime.barrier(TIMEOUT));
    let js_after = runtime.stats().js_renders();
    let gpui_after = view.read_with(&cx, |view, _| view.metrics().gpui_renders);
    eprintln!(
        "benchmark: (C) {} cached GPUI repaints ran {} JS render() calls",
        gpui_after - gpui_before,
        js_after - js_before
    );
    assert!(
        gpui_after - gpui_before >= SAMPLES as u64,
        "every repaint reached ShellView::render"
    );
    assert_eq!(js_after, js_before, "cached repaints never call into JS");

    if !cfg!(debug_assertions) {
        assert!(
            worker_median < Duration::from_millis(2),
            "invalidation {worker_median:?} misses the 2 ms target"
        );
        assert!(
            materialize_median < Duration::from_millis(1),
            "materialization {materialize_median:?} misses the 1 ms target"
        );
        eprintln!("benchmark: release targets met (end to end median {invalidation_median:?})");
    }
}
