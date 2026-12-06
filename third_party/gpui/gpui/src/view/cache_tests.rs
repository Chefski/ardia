use crate::{
    AnyView, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, ScaledPixels, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, TestAppContext, Window, WindowHandle, deferred, div, point, px,
    rgb, size,
};
use std::{cell::Cell, rc::Rc};

const ROW_WIDTH: f32 = 200.;
const ROW_HEIGHT: f32 = 20.;

#[derive(Default, Clone)]
struct Counters {
    renders: Rc<Cell<usize>>,
    downs: Rc<Cell<usize>>,
    downs_out: Rc<Cell<usize>>,
    overlay_downs: Rc<Cell<usize>>,
}

struct Row {
    color: u32,
    counters: Counters,
    overlay: bool,
    tooltip: bool,
}

struct Tip;

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(10.))
    }
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.counters.renders.set(self.counters.renders.get() + 1);
        let downs = self.counters.downs.clone();
        let downs_out = self.counters.downs_out.clone();
        let overlay_downs = self.counters.overlay_downs.clone();
        let color = self.color;
        div()
            .id("row")
            .debug_selector(move || format!("row-{color:x}"))
            .size_full()
            .bg(rgb(color))
            .on_mouse_down(MouseButton::Left, move |_, _, _| downs.set(downs.get() + 1))
            .on_mouse_down_out(move |_, _, _| downs_out.set(downs_out.get() + 1))
            .when(self.tooltip, |row| {
                row.tooltip(|_, cx| AnyView::from(cx.new(|_| Tip)))
            })
            .when(self.overlay, |row| {
                row.child(deferred(
                    div()
                        .id("overlay")
                        .debug_selector(move || format!("overlay-{color:x}"))
                        .absolute()
                        .left(px(150.))
                        .top(px(5.))
                        .size(px(10.))
                        .bg(rgb(0x00ff00))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            overlay_downs.set(overlay_downs.get() + 1);
                            cx.stop_propagation();
                        }),
                ))
            })
    }
}

use crate::prelude::FluentBuilder as _;

struct List {
    top: Pixels,
    clip: Pixels,
    width: Pixels,
    rows: Vec<Entity<Row>>,
    invalidate_first: bool,
    notify_first: bool,
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(first) = self.rows.first() {
            if self.invalidate_first {
                window.invalidate_view_cache(first.entity_id());
            }
            if self.notify_first {
                first.update(cx, |_, cx| cx.notify());
            }
        }
        let width = self.width;
        div().size_full().child(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .w(px(ROW_WIDTH))
                .h(self.clip)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top(self.top)
                        .left(px(0.))
                        .w(px(ROW_WIDTH))
                        .flex()
                        .flex_col()
                        .children(self.rows.iter().map(|row| {
                            row.clone().cached(
                                StyleRefinement::default()
                                    .flex_none()
                                    .w(width)
                                    .h(px(ROW_HEIGHT)),
                            )
                        })),
                ),
        )
    }
}

fn row_color(index: usize) -> u32 {
    0x100000 + index as u32
}

fn open_list(
    cx: &mut TestAppContext,
    count: usize,
    clip: Pixels,
    configure: impl Fn(&mut Row),
) -> (WindowHandle<List>, Vec<Counters>) {
    let mut counters = Vec::new();
    let mut rows = Vec::new();
    for index in 0..count {
        let row_counters = Counters::default();
        counters.push(row_counters.clone());
        let mut row = Row {
            color: row_color(index),
            counters: row_counters,
            overlay: false,
            tooltip: false,
        };
        configure(&mut row);
        rows.push(cx.new(|_| row));
    }
    let window = cx.open_window(size(px(800.), px(3000.)), move |_, _| List {
        top: px(10.),
        clip,
        width: px(ROW_WIDTH),
        rows,
        invalidate_first: false,
        notify_first: false,
    });
    draw(window, cx);
    (window, counters)
}

fn draw(window: WindowHandle<List>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
}

fn update_list(
    window: WindowHandle<List>,
    cx: &mut TestAppContext,
    update: impl FnOnce(&mut List),
) {
    cx.update_window(window.into(), |root, window, cx| {
        let list = root.downcast::<List>().expect("list root");
        list.update(cx, |list, cx| {
            update(list);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    })
    .expect("update list");
}

fn quad_of(window: WindowHandle<List>, cx: &mut TestAppContext, color: u32) -> crate::Quad {
    window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(color));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .find(|quad| quad.background == color)
                .copied()
                .expect("quad of color")
        })
        .expect("read quads")
}

fn device(bounds: Bounds<Pixels>) -> Bounds<ScaledPixels> {
    bounds.scale(2.)
}

fn row_bounds(top: f32, index: usize) -> Bounds<Pixels> {
    Bounds::new(
        point(px(0.), px(top + ROW_HEIGHT * index as f32)),
        size(px(ROW_WIDTH), px(ROW_HEIGHT)),
    )
}

fn renders(counters: &[Counters]) -> Vec<usize> {
    counters.iter().map(|c| c.renders.get()).collect()
}

#[gpui::test]
fn the_cache_hit_reports_whether_the_view_reused_its_cache(cx: &mut TestAppContext) {
    let (window, counters) = open_list(cx, 2, px(500.), |_| {});
    let first = window
        .update(cx, |list, _, _| list.rows[0].entity_id())
        .unwrap();
    let hit = |cx: &mut TestAppContext| {
        window
            .update(cx, |_, window, _| window.view_cache_hit(first))
            .unwrap()
    };
    let notify_first_and_draw = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |root, window, cx| {
            let list = root.downcast::<List>().unwrap();
            let first = list.read(cx).rows[0].clone();
            first.update(cx, |_, cx| cx.notify());
            window.draw(cx).clear(cx);
        })
        .unwrap()
    };
    notify_first_and_draw(cx);
    assert!(!hit(cx), "a rendered view is not a hit");

    update_list(window, cx, |_| {});
    assert!(hit(cx), "an unchanged view hits");

    update_list(window, cx, |list| list.top = px(31.5));
    assert!(!hit(cx), "a moved view renders again");

    update_list(window, cx, |_| {});
    assert!(hit(cx));

    notify_first_and_draw(cx);
    assert!(!hit(cx));
    assert_eq!(renders(&counters)[1], 2);
}

#[gpui::test]
fn notifying_a_view_while_drawing_it_waits_for_another_frame(cx: &mut TestAppContext) {
    let (window, counters) = open_list(cx, 2, px(500.), |_| {});
    update_list(window, cx, |list| list.notify_first = true);
    assert_eq!(renders(&counters), [1, 1], "the notify misses this frame");
    let pending = window
        .update(cx, |_, window, _| window.invalidator.is_dirty())
        .unwrap();
    assert!(!pending, "and schedules no frame of its own");
    update_list(window, cx, |list| list.notify_first = false);
    assert_eq!(renders(&counters), [2, 1], "the next frame renders it");
}

#[gpui::test]
fn invalidating_a_view_cache_while_drawing_renders_it_once_now(cx: &mut TestAppContext) {
    let (window, counters) = open_list(cx, 2, px(500.), |_| {});
    update_list(window, cx, |list| list.invalidate_first = true);
    assert_eq!(
        renders(&counters),
        [2, 1],
        "the invalidated view renders this frame"
    );
    let (pending, callbacks) = window
        .update(cx, |_, window, cx| {
            (
                window.invalidator.is_dirty(),
                window.simulate_next_frame(cx),
            )
        })
        .unwrap();
    assert!(!pending, "no frame is scheduled for it");
    assert_eq!(callbacks, 0);

    update_list(window, cx, |list| list.invalidate_first = false);
    assert_eq!(
        renders(&counters),
        [2, 1],
        "and the next frame hits its cache"
    );
    assert_eq!(
        quad_of(window, cx, row_color(0)).bounds,
        device(row_bounds(10., 0))
    );
}

fn quads_of<V: 'static>(
    window: WindowHandle<V>,
    cx: &mut TestAppContext,
    color: u32,
) -> Vec<Bounds<ScaledPixels>> {
    window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(color));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .map(|quad| quad.bounds)
                .collect()
        })
        .unwrap()
}

struct ProbeHolder {
    top: Pixels,
    child: AnyView,
}

impl Render for ProbeHolder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div().absolute().left(px(120.)).top(self.top).child(
                self.child
                    .clone()
                    .cached(StyleRefinement::default().size(px(20.))),
            ),
        )
    }
}

fn probe_move(
    window: WindowHandle<ProbeHolder>,
    cx: &mut TestAppContext,
    top: f32,
    invalidate: bool,
) {
    cx.update_window(window.into(), |root, window, cx| {
        let id = root
            .downcast::<ProbeHolder>()
            .unwrap()
            .update(cx, |root, cx| {
                root.top = px(top);
                cx.notify();
                root.child.entity_id()
            });
        if invalidate {
            window.invalidate_view_cache(id);
        }
        window.draw(cx).clear(cx);
    })
    .unwrap();
}

struct ControlProbe;

impl Render for ControlProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0xff00ff))
            .window_control_area(crate::WindowControlArea::Drag)
    }
}

struct TransactionProbe {
    child: Entity<Row>,
    retry: bool,
}

impl Render for TransactionProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let child = self.child.clone();
        let retry = self.retry;
        crate::canvas(
            move |_, window, cx| {
                let make = |y, window: &mut Window, cx: &mut crate::App| {
                    let mut element = child
                        .clone()
                        .cached(StyleRefinement::default().size(px(20.)))
                        .into_any_element();
                    element.prepaint_as_root(
                        point(px(4.), px(y)),
                        crate::AvailableSpace::min_size(),
                        window,
                        cx,
                    );
                    element
                };
                if retry {
                    let _ = window.transact(|window| {
                        make(10., window, cx);
                        Err::<(), ()>(())
                    });
                }
                make(10., window, cx)
            },
            |_, mut element, window, cx| element.paint(window, cx),
        )
        .size_full()
    }
}

#[gpui::test]
fn retried_prepaint_uses_previous_frame_as_source(cx: &mut TestAppContext) {
    let child = cx.new(|_| Row {
        color: 0x777777,
        counters: Counters::default(),
        overlay: false,
        tooltip: false,
    });
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| TransactionProbe {
        child: child.clone(),
        retry: false,
    });
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    assert_eq!(quads_of(window, cx, 0x777777)[0].top().0, 20.);
    cx.update_window(window.into(), |root, window, cx| {
        root.downcast::<TransactionProbe>()
            .unwrap()
            .update(cx, |root, cx| {
                root.retry = true;
                cx.notify();
            });
        window.draw(cx).clear(cx);
    })
    .unwrap();
    assert_eq!(quads_of(window, cx, 0x777777).len(), 1);
    assert_eq!(quads_of(window, cx, 0x777777)[0].top().0, 20.);
}

struct DiscardedProbe {
    child: Entity<Row>,
    discard: bool,
}

impl Render for DiscardedProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let child = self.child.clone();
        let discard = self.discard;
        crate::canvas(
            move |_, window, cx| {
                let make = |y, window: &mut Window, cx: &mut crate::App| {
                    let mut element = child
                        .clone()
                        .cached(StyleRefinement::default().size(px(20.)))
                        .into_any_element();
                    element.prepaint_as_root(
                        point(px(4.), px(y)),
                        crate::AvailableSpace::min_size(),
                        window,
                        cx,
                    );
                    element
                };
                if discard {
                    let _ = window.transact(|window| {
                        make(10., window, cx);
                        Err::<(), ()>(())
                    });
                    None
                } else {
                    Some(make(10., window, cx))
                }
            },
            |_, element, window, cx| {
                if let Some(mut element) = element {
                    element.paint(window, cx);
                }
            },
        )
        .size_full()
    }
}

#[gpui::test]
fn rolled_back_view_does_not_report_a_hit(cx: &mut TestAppContext) {
    let child = cx.new(|_| Row {
        color: 0x777777,
        counters: Counters::default(),
        overlay: false,
        tooltip: false,
    });
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| DiscardedProbe {
        child: child.clone(),
        discard: false,
    });
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    cx.update_window(window.into(), |root, window, cx| {
        root.downcast::<DiscardedProbe>()
            .unwrap()
            .update(cx, |root, cx| {
                root.discard = true;
                cx.notify();
            });
        window.draw(cx).clear(cx);
    })
    .unwrap();
    assert!(quads_of(window, cx, 0x777777).is_empty());
    let hit = window
        .update(cx, |_, window, _| window.view_cache_hit(child.entity_id()))
        .unwrap();
    assert!(!hit);
}

struct A11yRow;

impl Render for A11yRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("a11y-row")
            .size_full()
            .role(accesskit::Role::Button)
            .aria_label("probe row")
    }
}

#[gpui::test]
fn a_reused_view_keeps_its_accessibility_node(cx: &mut TestAppContext) {
    let child = cx.new(|_| A11yRow);
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| ProbeHolder {
        top: px(10.),
        child: child.clone().into(),
    });
    window
        .update(cx, |_, window, _| {
            window.a11y = crate::window::a11y::A11y::new(
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                false,
                None,
            );
        })
        .unwrap();
    let tree = |cx: &mut TestAppContext| {
        window
            .update(cx, |_, window, _| {
                window.debug_a11y_tree_json().unwrap_or_default()
            })
            .unwrap()
    };
    probe_move(window, cx, 10., true);
    assert!(tree(cx).contains("probe row"));
    probe_move(window, cx, 10., false);
    assert!(
        tree(cx).contains("probe row"),
        "an exact hit keeps the node"
    );
}

#[gpui::test]
fn toggle_accessibility_and_resume_replay(cx: &mut TestAppContext) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let child = cx.new(|_| A11yRow);
    let id = child.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| ProbeHolder {
        top: px(10.),
        child: child.into(),
    });
    let flag = Arc::new(AtomicBool::new(false));
    window
        .update(cx, |_, window, _| {
            window.a11y = crate::window::a11y::A11y::new(flag.clone(), false, None);
        })
        .unwrap();
    probe_move(window, cx, 10., true);
    let hit = |cx: &mut TestAppContext| {
        window
            .update(cx, |_, window, _| window.view_cache_hit(id))
            .unwrap()
    };
    probe_move(window, cx, 10., false);
    assert!(hit(cx));
    flag.store(true, Ordering::SeqCst);
    probe_move(window, cx, 10., false);
    assert!(!hit(cx));
    let tree = window
        .update(cx, |_, window, _| {
            window.debug_a11y_tree_json().unwrap_or_default()
        })
        .unwrap();
    assert!(tree.contains("probe row"));
    flag.store(false, Ordering::SeqCst);
    probe_move(window, cx, 10., false);
    assert!(hit(cx));
}

#[gpui::test]
fn nested_exact_replay_does_not_duplicate_window_controls(cx: &mut TestAppContext) {
    struct NestedControl(Entity<ControlProbe>);
    impl Render for NestedControl {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                self.0
                    .clone()
                    .cached(StyleRefinement::default().size(px(20.))),
            )
        }
    }
    let control = cx.new(|_| ControlProbe);
    let outer = cx.new(|_| NestedControl(control));
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| ProbeHolder {
        top: px(10.),
        child: outer.into(),
    });
    for top in [10., 10., 40., 40.] {
        probe_move(window, cx, top, false);
        window
            .update(cx, |_, window, _| {
                assert_eq!(window.rendered_frame.window_control_hitboxes.len(), 1);
                assert_eq!(
                    window.rendered_frame.window_control_hitboxes[0]
                        .1
                        .bounds
                        .top(),
                    px(top)
                );
            })
            .unwrap();
    }
}

struct Probe3RemQuad;

impl Render for Probe3RemQuad {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().w(crate::rems(1.)).h(px(5.)).bg(rgb(0x447799)))
    }
}

#[gpui::test]
fn an_exact_hit_tracks_a_changed_rem_size(cx: &mut TestAppContext) {
    let child = cx.new(|_| Probe3RemQuad);
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| ProbeHolder {
        top: px(10.),
        child: child.into(),
    });
    window
        .update(cx, |_, window, _| window.set_rem_size(px(10.)))
        .unwrap();
    probe_move(window, cx, 10., true);
    assert_eq!(quads_of(window, cx, 0x447799)[0].size.width.0, 20.);
    window
        .update(cx, |_, window, _| window.set_rem_size(px(15.)))
        .unwrap();
    probe_move(window, cx, 10., false);
    assert_eq!(quads_of(window, cx, 0x447799)[0].size.width.0, 30.);
}

struct PlainHolder {
    top: Pixels,
    child: Entity<Row>,
}

impl Render for PlainHolder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div().absolute().top(self.top).child(
                self.child
                    .clone()
                    .cached(StyleRefinement::default().size(px(20.))),
            ),
        )
    }
}

#[gpui::test]
fn a_cached_view_renders_again_when_it_moves(cx: &mut TestAppContext) {
    let counters = Counters::default();
    let child = cx.new(|_| Row {
        color: 0x515151,
        counters: counters.clone(),
        overlay: false,
        tooltip: false,
    });
    let id = child.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder {
        top: px(10.),
        child,
    });
    let move_to = |cx: &mut TestAppContext, top: f32| {
        cx.update_window(window.into(), |root, window, cx| {
            root.downcast::<PlainHolder>()
                .unwrap()
                .update(cx, |holder, cx| {
                    holder.top = px(top);
                    cx.notify();
                });
            window.draw(cx).clear(cx);
            window.view_cache_hit(id)
        })
        .unwrap()
    };
    assert!(move_to(cx, 10.), "an exact hit reuses");
    let before = counters.renders.get();
    assert!(!move_to(cx, 40.));
    assert_eq!(counters.renders.get(), before + 1);
    assert_eq!(quads_of(window, cx, 0x515151)[0].top().0, 80.);
}

#[gpui::test]
fn a_fixed_pixel_view_keeps_its_exact_hit_when_the_rem_size_changes(cx: &mut TestAppContext) {
    let counters = Counters::default();
    let row = cx.new(|_| Row {
        color: 0x50ff57,
        counters: counters.clone(),
        overlay: false,
        tooltip: false,
    });
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder {
        top: px(10.),
        child: row.clone(),
    });
    let run = |cx: &mut TestAppContext, rem_size| {
        cx.update_window(window.into(), |_, window, cx| {
            window.set_rem_size(px(rem_size));
            window.draw(cx).clear(cx);
            window.view_cache_hit(row.entity_id())
        })
        .unwrap()
    };
    run(cx, 10.);
    assert!(run(cx, 10.));
    let renders = counters.renders.get();
    assert_eq!((run(cx, 15.), counters.renders.get()), (true, renders));
}

fn rem_run<V: 'static>(
    window: WindowHandle<V>,
    cx: &mut TestAppContext,
    view: crate::EntityId,
    top: Option<(f32, fn(&mut V, Pixels))>,
    rem_size: f32,
) -> bool {
    cx.update_window(window.into(), |root, window, cx| {
        window.set_rem_size(px(rem_size));
        if let Some((top, set)) = top {
            root.downcast::<V>().unwrap().update(cx, |root, cx| {
                set(root, px(top));
                cx.notify();
            });
        }
        window.draw(cx).clear(cx);
        window.view_cache_hit(view)
    })
    .unwrap()
}

struct Probe5RemParent(Entity<Probe3RemQuad>, bool);

impl Render for Probe5RemParent {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let child = self
            .0
            .clone()
            .cached(StyleRefinement::default().size(px(20.)));
        div().size(px(20.)).child(if self.1 {
            deferred(child).into_any_element()
        } else {
            child.into_any_element()
        })
    }
}

#[gpui::test]
fn a_rem_dependent_child_makes_its_fixed_pixel_parent_miss(cx: &mut TestAppContext) {
    for deferred_child in [false, true] {
        let child = cx.new(|_| Probe3RemQuad);
        let parent = cx.new(|_| Probe5RemParent(child, deferred_child));
        let id = parent.entity_id();
        let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder2 {
            child: parent.into(),
        });
        rem_run::<PlainHolder2>(window, cx, id, None, 10.);
        assert!(rem_run::<PlainHolder2>(window, cx, id, None, 10.));
        assert_eq!(quads_of(window, cx, 0x447799)[0].size.width.0, 20.);
        assert!(!rem_run::<PlainHolder2>(window, cx, id, None, 15.));
        assert_eq!(quads_of(window, cx, 0x447799)[0].size.width.0, 30.);
    }
}

struct PlainHolder2 {
    child: AnyView,
}

impl Render for PlainHolder2 {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            self.child
                .clone()
                .cached(StyleRefinement::default().size(px(20.))),
        )
    }
}

struct Probe6PaintEnvironment {
    child: crate::AnyElement,
    clip_height: Pixels,
    rem: Option<Pixels>,
}

impl crate::Element for Probe6PaintEnvironment {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<crate::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        window: &mut Window,
        cx: &mut crate::App,
    ) -> (crate::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut crate::App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut crate::App,
    ) {
        let mask = crate::ContentMask {
            bounds: Bounds::new(bounds.origin, size(bounds.size.width, self.clip_height)),
        };
        window.with_content_mask(Some(mask), |window| {
            window.with_rem_size(self.rem, |window| self.child.paint(window, cx));
        });
    }
}

struct Probe6RemPaintRow;

impl Render for Probe6RemPaintRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::canvas(
            |_, _, _| {},
            |bounds, _, window, _| {
                let width = window.rem_size();
                window.paint_quad(crate::fill(
                    Bounds::new(bounds.origin, size(width, bounds.size.height)),
                    rgb(0x601234),
                ));
            },
        )
        .size_full()
    }
}

struct Probe6EnvironmentHolder {
    row: AnyView,
    top: Pixels,
    clip_height: Pixels,
    rem: Option<Pixels>,
}

impl Render for Probe6EnvironmentHolder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let child = self
            .row
            .clone()
            .cached(StyleRefinement::default().size(px(20.)));
        Probe6PaintEnvironment {
            child: div()
                .size_full()
                .child(div().absolute().top(self.top).left(px(10.)).child(child))
                .into_any_element(),
            clip_height: self.clip_height,
            rem: self.rem,
        }
    }
}

fn env_frame(
    cx: &mut TestAppContext,
    window: WindowHandle<Probe6EnvironmentHolder>,
    top: f32,
    clip_height: f32,
    rem: Option<f32>,
    force: bool,
) -> (bool, Bounds<ScaledPixels>) {
    cx.update_window(window.into(), |root, window, cx| {
        let root = root.downcast::<Probe6EnvironmentHolder>().unwrap();
        let id = root.update(cx, |root, cx| {
            root.top = px(top);
            root.clip_height = px(clip_height);
            root.rem = rem.map(px);
            cx.notify();
            root.row.entity_id()
        });
        if force {
            window.invalidate_view_cache(id);
        }
        window.draw(cx).clear(cx);
        let quad = window
            .rendered_frame
            .scene
            .quads
            .iter()
            .find(|quad| quad.background == crate::Background::from(rgb(0x601234)))
            .unwrap();
        (
            window.view_cache_hit(id),
            quad.bounds.intersect(&quad.content_mask.bounds),
        )
    })
    .unwrap()
}

#[gpui::test]
fn exact_paint_clip_upstream_behavior(cx: &mut TestAppContext) {
    let row = cx.new(|_| Probe6RemPaintRow);
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| Probe6EnvironmentHolder {
        row: row.into(),
        top: px(40.),
        clip_height: px(200.),
        rem: None,
    });
    env_frame(cx, window, 40., 200., None, true);
    let hit = env_frame(cx, window, 40., 50., None, false);
    let fresh = env_frame(cx, window, 40., 50., None, true);
    assert!(hit.0);
    assert_eq!(hit.1.bottom().0, 120.);
    assert_eq!(fresh.1.bottom().0, 100.);
}

struct Probe6RolledBackRem;

impl Render for Probe6RolledBackRem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::canvas(
            |_, window, _| {
                let _ = window.transact(|window| Err::<(), _>(window.rem_size()));
            },
            |bounds, _, window, _| window.paint_quad(crate::fill(bounds, rgb(0x601236))),
        )
        .size_full()
    }
}

#[gpui::test]
fn rolled_back_rem_read_does_not_change_exact_hit(cx: &mut TestAppContext) {
    let leaf = cx.new(|_| Probe6RolledBackRem);
    let id = leaf.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder2 {
        child: leaf.into(),
    });
    rem_run::<PlainHolder2>(window, cx, id, None, 10.);
    assert!(rem_run::<PlainHolder2>(window, cx, id, None, 10.));
    assert!(rem_run::<PlainHolder2>(window, cx, id, None, 15.));
}

struct Probe6TextRow(u8);

impl Render for Probe6TextRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content = div().size_full().child("row");
        match self.0 {
            0 => content,
            1 => content.text_size(px(10.)).line_height(crate::rems(1.)),
            _ => content
                .text_size(crate::rems(1.))
                .line_height(crate::relative(1.5)),
        }
    }
}

#[gpui::test]
fn text_measurement_reuse_keeps_rem_dependencies(cx: &mut TestAppContext) {
    for variant in 0..3 {
        let leaf = cx.new(|_| Probe6TextRow(variant));
        let id = leaf.entity_id();
        let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder2 {
            child: leaf.into(),
        });
        rem_run::<PlainHolder2>(window, cx, id, None, 10.);
        cx.update_window(window.into(), |_, window, cx| {
            window.invalidate_view_cache(id);
            window.draw(cx).clear(cx);
        })
        .unwrap();
        assert!(rem_run::<PlainHolder2>(window, cx, id, None, 10.));
        assert!(
            !rem_run::<PlainHolder2>(window, cx, id, None, 15.),
            "variant {variant}"
        );
    }
}

struct Probe8Row {
    quad: bool,
}

impl Render for Probe8Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let quad = self.quad;
        crate::canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let mut path = crate::PathBuilder::fill();
                path.move_to(b.origin);
                path.line_to(point(b.right(), b.top()));
                path.line_to(b.bottom_right());
                path.line_to(point(b.left(), b.bottom()));
                path.close();
                w.paint_path(path.build().unwrap(), rgb(0x4078a0));
                let inset = Bounds::new(point(b.left(), b.top() + px(0.1)), size(px(20.), px(7.2)));
                if quad {
                    w.paint_quad(crate::fill(inset, rgb(0x5080a0)));
                }
            },
        )
        .size_full()
    }
}

struct Probe8FadeParent {
    row: Entity<Probe8Row>,
    top: Pixels,
    fade: Pixels,
    fade_at_prepaint: bool,
}

impl Render for Probe8FadeParent {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let top = self.top;
        let row = self.row.clone();
        let mask = crate::FadeMask {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(190.), self.fade)),
            edge: crate::FadeEdge::Bottom,
            length: px(20.),
        };
        let fade_at_prepaint = self.fade_at_prepaint;
        crate::canvas(
            move |_, w, cx| {
                let mut child = row
                    .cached(StyleRefinement::default().size(px(25.)))
                    .into_any_element();
                let mut prepaint = |w: &mut Window| {
                    child.prepaint_as_root(
                        point(px(10.), top),
                        crate::AvailableSpace::min_size(),
                        w,
                        cx,
                    )
                };
                if fade_at_prepaint {
                    w.with_fade_mask(mask, prepaint);
                } else {
                    prepaint(w);
                }
                child
            },
            move |_, mut child: crate::AnyElement, w, cx| {
                w.with_fade_mask(mask, |w| child.paint(w, cx));
            },
        )
        .size_full()
    }
}

fn open_fade_parent(
    cx: &mut TestAppContext,
    row: &Entity<Probe8Row>,
    fade_at_prepaint: bool,
) -> WindowHandle<Probe8FadeParent> {
    cx.open_window(size(px(200.), px(200.)), |_, _| Probe8FadeParent {
        row: row.clone(),
        top: px(90.),
        fade: px(135.),
        fade_at_prepaint,
    })
}

fn set_fade(root: crate::AnyView, cx: &mut crate::App, fade: f32) {
    root.downcast::<Probe8FadeParent>()
        .unwrap()
        .update(cx, |root, cx| {
            root.fade = px(fade);
            cx.notify();
        });
}

fn faded_frame_quads(window: &mut Window, cx: &mut crate::App, row: crate::EntityId) -> usize {
    window.invalidate_view_cache(row);
    window.draw(cx).clear(cx);
    window.rendered_frame.scene.quads.len()
}

#[gpui::test]
fn nonopted_stationary_row_keeps_hitting_under_a_paint_only_fade(cx: &mut TestAppContext) {
    let row = cx.new(|_| Probe8Row { quad: true });
    let win = open_fade_parent(cx, &row, false);
    cx.update_window(win.into(), |_, w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        let hits = std::array::from_fn::<_, 3, _>(|_| {
            w.draw(cx).clear(cx);
            w.view_cache_hit(row.entity_id())
        });
        assert_eq!(hits, [true; 3]);
    })
    .unwrap();
}

fn activate_accessibility<V: 'static>(window: WindowHandle<V>, cx: &mut TestAppContext) {
    window
        .update(cx, |_, window, _| {
            window.a11y = crate::window::a11y::A11y::new(
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                false,
                None,
            );
        })
        .unwrap();
}

fn accessibility_tree<V: 'static>(window: WindowHandle<V>, cx: &mut TestAppContext) -> String {
    window
        .update(cx, |_, window, _| {
            window.debug_a11y_tree_json().unwrap_or_default()
        })
        .unwrap()
}

#[gpui::test]
fn every_cached_view_renders_fresh_while_accessibility_is_active(cx: &mut TestAppContext) {
    let plain = cx.new(|_| A11yRow);
    let plain_id = plain.entity_id();
    let plain_window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder2 {
        child: plain.into(),
    });
    activate_accessibility(plain_window, cx);
    for _ in 0..3 {
        assert!(!rem_run::<PlainHolder2>(
            plain_window,
            cx,
            plain_id,
            None,
            16.
        ));
        assert!(accessibility_tree(plain_window, cx).contains("probe row"));
    }
}

#[gpui::test]
fn an_exact_hit_keeps_its_window_control_hitboxes(cx: &mut TestAppContext) {
    let control = cx.new(|_| ControlProbe);
    let id = control.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| PlainHolder2 {
        child: control.into(),
    });
    rem_run::<PlainHolder2>(window, cx, id, None, 16.);
    for _ in 0..3 {
        assert!(rem_run::<PlainHolder2>(window, cx, id, None, 16.));
        let controls = window
            .update(cx, |_, window, _| {
                window
                    .rendered_frame
                    .window_control_hitboxes
                    .iter()
                    .map(|(area, hitbox)| (*area, hitbox.bounds))
                    .collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(
            controls,
            [(
                crate::WindowControlArea::Drag,
                Bounds::new(point(px(0.), px(0.)), size(px(20.), px(20.)))
            )]
        );
    }
}

#[crate::test]
fn a_changed_paint_only_fade_redraws_the_exact_hit_on_the_next_frame(cx: &mut TestAppContext) {
    let row = cx.new(|_| Probe8Row { quad: true });
    let win = open_fade_parent(cx, &row, false);
    cx.update_window(win.into(), |root, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        assert_eq!(window.simulate_next_frame(cx), 0);
        set_fade(root.clone(), cx, 95.);
        window.draw(cx).clear(cx);
        assert!(window.view_cache_hit(row.entity_id()));
        let stale = window.rendered_frame.scene.quads.len();
        assert_eq!(
            window.simulate_next_frame(cx),
            1,
            "replaying output painted under another fade schedules its redraw"
        );
        window.draw(cx).clear(cx);
        assert!(!window.view_cache_hit(row.entity_id()));
        let redrawn = window.rendered_frame.scene.quads.len();
        assert_eq!(redrawn, faded_frame_quads(window, cx, row.entity_id()));
        assert_ne!(stale, redrawn);
        window.draw(cx).clear(cx);
        assert!(window.view_cache_hit(row.entity_id()));
        assert_eq!(window.rendered_frame.scene.quads.len(), redrawn);
        assert_eq!(window.simulate_next_frame(cx), 0);
    })
    .unwrap();
}

#[crate::test]
fn a_fade_also_pushed_at_prepaint_misses_in_the_same_frame(cx: &mut TestAppContext) {
    let row = cx.new(|_| Probe8Row { quad: true });
    let win = open_fade_parent(cx, &row, true);
    cx.update_window(win.into(), |root, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        assert!(window.view_cache_hit(row.entity_id()));
        assert_eq!(window.simulate_next_frame(cx), 0);
        set_fade(root.clone(), cx, 95.);
        window.draw(cx).clear(cx);
        assert!(!window.view_cache_hit(row.entity_id()));
        let drawn = window.rendered_frame.scene.quads.len();
        assert_eq!(window.simulate_next_frame(cx), 0);
        assert_eq!(drawn, faded_frame_quads(window, cx, row.entity_id()));
    })
    .unwrap();
}

#[gpui::test]
fn a_paint_only_rem_change_redraws_a_rem_dependent_hit_on_the_next_frame(cx: &mut TestAppContext) {
    let row = cx.new(|_| Probe6RemPaintRow);
    let row_id = row.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| Probe6EnvironmentHolder {
        row: row.into(),
        top: px(40.),
        clip_height: px(200.),
        rem: Some(px(10.)),
    });
    let initial = env_frame(cx, window, 40., 200., Some(10.), true);
    let stale = env_frame(cx, window, 40., 200., Some(15.), false);
    assert!(stale.0);
    assert_eq!(stale.1.size.width, initial.1.size.width);
    let (requested, redrawn_hit, redrawn_width) = cx
        .update_window(window.into(), |_, window, cx| {
            let requested = window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let width = window
                .rendered_frame
                .scene
                .quads
                .iter()
                .find(|quad| quad.background == crate::Background::from(rgb(0x601234)))
                .unwrap()
                .bounds
                .size
                .width;
            (requested, window.view_cache_hit(row_id), width)
        })
        .unwrap();
    assert_eq!(requested, 1, "the stale replay schedules its redraw");
    assert!(!redrawn_hit);
    let fresh = env_frame(cx, window, 40., 200., Some(15.), true);
    assert_ne!(initial.1.size.width, fresh.1.size.width);
    assert_eq!(redrawn_width, fresh.1.size.width);
    let settled = env_frame(cx, window, 40., 200., Some(15.), false);
    assert!(settled.0);
    assert_eq!(settled.1.size.width, fresh.1.size.width);
}

struct PlacedTwice(Entity<Row>);

impl Render for PlacedTwice {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            self.0
                .clone()
                .cached(StyleRefinement::default().size(px(20.))),
        )
    }
}

struct TwoCachedParents(Entity<PlacedTwice>, Entity<PlacedTwice>);

impl Render for TwoCachedParents {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                self.0
                    .clone()
                    .cached(StyleRefinement::default().size(px(20.))),
            )
            .child(
                self.1
                    .clone()
                    .cached(StyleRefinement::default().size(px(20.))),
            )
    }
}

fn quads_of_color(window: &Window, color: u32) -> usize {
    window
        .rendered_frame
        .scene
        .quads
        .iter()
        .filter(|quad| quad.background == crate::Background::from(rgb(color)))
        .count()
}

fn redraw_a_shared_view(cx: &mut TestAppContext, notify: bool) {
    let child = cx.new(|_| Row {
        color: 0x777777,
        counters: Counters::default(),
        overlay: false,
        tooltip: false,
    });
    let first = cx.new(|_| PlacedTwice(child.clone()));
    let second = cx.new(|_| PlacedTwice(child.clone()));
    let window = cx.open_window(size(px(300.), px(200.)), {
        let (first, second) = (first.clone(), second.clone());
        |_, _| TwoCachedParents(first, second)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        assert_eq!(quads_of_color(window, 0x777777), 2);
        window.draw(cx).clear(cx);
        assert!(window.view_cache_hit(first.entity_id()));
        assert!(window.view_cache_hit(second.entity_id()));
        child.update(cx, |row, cx| {
            row.color = 0x123456;
            if notify {
                cx.notify();
            }
        });
        if !notify {
            window.invalidate_view_cache(child.entity_id());
        }
        window.draw(cx).clear(cx);
        assert_eq!(quads_of_color(window, 0x123456), 2);
    })
    .unwrap();
}

#[gpui::test]
fn invalidating_a_shared_view_redraws_every_placement(cx: &mut TestAppContext) {
    redraw_a_shared_view(cx, false);
}

#[gpui::test]
fn notifying_a_shared_view_redraws_every_placement(cx: &mut TestAppContext) {
    redraw_a_shared_view(cx, true);
}

#[gpui::test]
fn changing_rem_after_removing_a_leading_deferred_does_not_read_stale_ranges(
    cx: &mut TestAppContext,
) {
    struct Parent(Entity<crate::EmptyView>);
    impl Render for Parent {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                self.0
                    .clone()
                    .cached(StyleRefinement::default().size(px(10.))),
            )
        }
    }
    struct Root {
        parent: Entity<Parent>,
        leading: bool,
    }
    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .when(self.leading, |root| {
                    root.child(crate::deferred(div().absolute().size(px(2.))))
                })
                .child(
                    self.parent
                        .clone()
                        .cached(StyleRefinement::default().size(px(30.))),
                )
        }
    }

    let leaf = cx.new(|_| crate::EmptyView);
    let parent = cx.new(|_| Parent(leaf));
    let id = parent.entity_id();
    let window = cx.open_window(size(px(300.), px(200.)), |_, _| Root {
        parent,
        leading: true,
    });
    let draw = |cx: &mut TestAppContext, leading, rem, invalidate| {
        cx.update_window(window.into(), |root, window, cx| {
            root.downcast::<Root>()
                .unwrap()
                .update(cx, |root, _| root.leading = leading);
            window.set_rem_size(px(rem));
            if invalidate {
                window.invalidate_view_cache(id);
            }
            window.draw(cx).clear(cx);
            window.view_cache_hit(id)
        })
        .unwrap()
    };
    draw(cx, true, 10., true);
    assert!(
        draw(cx, false, 10., false),
        "the outer view reuses its cache after the unrelated deferred is removed"
    );
    assert!(
        !draw(cx, false, 15., true),
        "a forced miss must not inspect the child's old deferred offsets"
    );
}

struct NestedLead {
    lines: usize,
    text: bool,
}

impl Render for NestedLead {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = self.text;
        div()
            .flex()
            .flex_col()
            .children((0..self.lines).map(move |line| {
                div()
                    .h(px(10.))
                    .bg(rgb(0x220000 + line as u32))
                    .when(text, |row| row.child(format!("lead line {line}")))
            }))
    }
}

struct NestedInner;

impl Render for NestedInner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x00aa55))
            .child("inner one")
            .child("inner two")
    }
}

struct NestedOuter {
    inner: Entity<NestedInner>,
}

impl Render for NestedOuter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                self.inner
                    .clone()
                    .cached(StyleRefinement::default().w(px(100.)).h(px(40.))),
            )
            .child(div().h(px(10.)).bg(rgb(0x0000aa)))
    }
}

struct NestedRoot {
    lead: Entity<NestedLead>,
    outer: Entity<NestedOuter>,
    outer_cached: bool,
}

impl Render for NestedRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let outer = if self.outer_cached {
            self.outer
                .clone()
                .cached(StyleRefinement::default().w(px(200.)).h(px(100.)))
                .into_any_element()
        } else {
            div()
                .w(px(200.))
                .h(px(100.))
                .child(self.outer.clone())
                .into_any_element()
        };
        div()
            .size_full()
            .child(div().h(px(200.)).child(self.lead.clone()))
            .child(outer)
    }
}

fn nested_inner_quads(text: bool, cx: &mut TestAppContext) -> Vec<Bounds<ScaledPixels>> {
    let lead = cx.new(|_| NestedLead { lines: 12, text });
    let inner = cx.new(|_| NestedInner);
    let outer = cx.new(|_| NestedOuter { inner });
    let window = cx.open_window(size(px(400.), px(400.)), {
        let (lead, outer) = (lead.clone(), outer.clone());
        move |_, _| NestedRoot {
            lead,
            outer,
            outer_cached: true,
        }
    });
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
    lead.update(cx, |lead, cx| {
        lead.lines = 1;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
    cx.update_window(window.into(), |root, window, cx| {
        root.downcast::<NestedRoot>()
            .expect("root")
            .update(cx, |root, cx| {
                root.outer_cached = false;
                cx.notify();
            });
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x00aa55));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .map(|quad| quad.bounds)
                .collect()
        })
        .expect("read quads")
}

#[gpui::test]
fn a_view_replayed_inside_its_cached_parent_reuses_text_from_the_last_frame(
    cx: &mut TestAppContext,
) {
    assert_eq!(
        nested_inner_quads(true, cx),
        vec![device(Bounds::new(
            point(px(0.), px(200.)),
            size(px(100.), px(40.))
        ))]
    );
}

#[gpui::test]
fn a_view_replayed_inside_its_cached_parent_reuses_paint_from_the_last_frame(
    cx: &mut TestAppContext,
) {
    assert_eq!(
        nested_inner_quads(false, cx),
        vec![device(Bounds::new(
            point(px(0.), px(200.)),
            size(px(100.), px(40.))
        ))]
    );
}

struct RolledBackFirst {
    first: Option<crate::AnyElement>,
    second: crate::AnyElement,
}

impl crate::Element for RolledBackFirst {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<crate::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        window: &mut Window,
        cx: &mut crate::App,
    ) -> (crate::LayoutId, ()) {
        let mut children = Vec::new();
        if let Some(first) = self.first.as_mut() {
            children.push(first.request_layout(window, cx));
        }
        children.push(self.second.request_layout(window, cx));
        let mut style = crate::Style::default();
        style.size.width = px(200.).into();
        style.size.height = px(100.).into();
        (window.request_layout(style, children, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut crate::App,
    ) {
        if let Some(first) = self.first.as_mut() {
            let _ = window.transact(|window| {
                first.prepaint(window, cx);
                Err::<(), ()>(())
            });
        }
        self.second.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&crate::GlobalElementId>,
        _: Option<&crate::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut crate::App,
    ) {
        self.second.paint(window, cx);
    }
}

struct RollbackRoot {
    lead: Entity<NestedLead>,
    outer: Entity<NestedOuter>,
    retry: bool,
}

impl Render for RollbackRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let placed = |element: crate::AnyElement| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(200.))
                .h(px(100.))
                .child(element)
                .into_any_element()
        };
        let cached = || {
            placed(
                self.outer
                    .clone()
                    .cached(StyleRefinement::default().w(px(200.)).h(px(100.)))
                    .into_any_element(),
            )
        };
        let (first, second) = if self.retry {
            (
                Some(cached()),
                placed(self.outer.clone().into_any_element()),
            )
        } else {
            (None, cached())
        };
        div()
            .size_full()
            .child(div().h(px(200.)).child(self.lead.clone()))
            .child(
                div()
                    .relative()
                    .w(px(200.))
                    .h(px(100.))
                    .child(RolledBackFirst { first, second }),
            )
    }
}

#[gpui::test]
fn a_rolled_back_replay_leaves_nested_views_reading_the_frame_they_were_drawn_in(
    cx: &mut TestAppContext,
) {
    let lead = cx.new(|_| NestedLead {
        lines: 1,
        text: true,
    });
    let inner = cx.new(|_| NestedInner);
    let outer = cx.new(|_| NestedOuter { inner });
    let window = cx.open_window(size(px(400.), px(400.)), {
        let (lead, outer) = (lead.clone(), outer.clone());
        move |_, _| RollbackRoot {
            lead,
            outer,
            retry: false,
        }
    });
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
    cx.update_window(window.into(), |root, window, cx| {
        lead.update(cx, |lead, cx| {
            lead.lines = 12;
            cx.notify();
        });
        root.downcast::<RollbackRoot>()
            .expect("root")
            .update(cx, |root, cx| {
                root.retry = true;
                cx.notify();
            });
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    let inner_quads = window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x00aa55));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .map(|quad| quad.bounds)
                .collect::<Vec<_>>()
        })
        .expect("read quads");
    assert_eq!(
        inner_quads,
        vec![device(Bounds::new(
            point(px(0.), px(200.)),
            size(px(100.), px(40.))
        ))]
    );
}

struct QuadChild;

impl Render for QuadChild {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(0x5500aa))
    }
}

struct HiddenParentRoot {
    lead: Entity<NestedLead>,
    child: Entity<QuadChild>,
    hidden: bool,
}

impl Render for HiddenParentRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().h(px(200.)).child(self.lead.clone()))
            .child(
                div()
                    .w(px(100.))
                    .h(px(40.))
                    .when(self.hidden, |parent| parent.invisible())
                    .child(
                        self.child
                            .clone()
                            .cached(StyleRefinement::default().w(px(100.)).h(px(40.))),
                    ),
            )
    }
}

#[gpui::test]
fn a_view_hidden_for_a_frame_paints_again_instead_of_replaying_an_older_frame(
    cx: &mut TestAppContext,
) {
    let lead = cx.new(|_| NestedLead {
        lines: 12,
        text: false,
    });
    let child = cx.new(|_| QuadChild);
    let window = cx.open_window(size(px(400.), px(400.)), {
        let (lead, child) = (lead.clone(), child.clone());
        move |_, _| HiddenParentRoot {
            lead,
            child,
            hidden: false,
        }
    });
    let set = |cx: &mut TestAppContext, lines: usize, hidden: bool| {
        cx.update_window(window.into(), |root, window, cx| {
            lead.update(cx, |lead, cx| {
                lead.lines = lines;
                cx.notify();
            });
            root.downcast::<HiddenParentRoot>()
                .expect("root")
                .update(cx, |root, cx| {
                    root.hidden = hidden;
                    cx.notify();
                });
            window.draw(cx).clear(cx);
        })
        .expect("draw");
    };
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
    set(cx, 12, true);
    set(cx, 0, false);
    let child_quads = window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x5500aa));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .count()
        })
        .expect("read quads");
    assert_eq!(child_quads, 1, "the child paints once it shows again");
}

struct GlassGroupOuter {
    inner: Entity<QuadChild>,
}

impl Render for GlassGroupOuter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(100.))
                    .h(px(100.))
                    .opacity(0.5)
                    .opacity_group()
                    .child(
                        crate::canvas(
                            |_, _, _| {},
                            |bounds, _, window, _| {
                                let scaled = bounds.scale(window.scale_factor());
                                window.next_frame.scene.insert_liquid_glass_with_fallback(
                                    crate::LiquidGlassRegion {
                                        id: 7,
                                        order: 0,
                                        bounds: scaled,
                                        content_mask: scaled,
                                        corner_radius: ScaledPixels(0.),
                                        tint: None,
                                        style: Default::default(),
                                        group_id: None,
                                        alpha: 0.7,
                                        triangle: None,
                                    },
                                    Vec::new(),
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .child(
                div().absolute().top(px(150.)).left_0().child(
                    self.inner
                        .clone()
                        .cached(StyleRefinement::default().w(px(100.)).h(px(40.))),
                ),
            )
    }
}

struct GlassGroupRoot {
    outer: Entity<GlassGroupOuter>,
    underlay: bool,
    outer_cached: bool,
}

impl Render for GlassGroupRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let outer = if self.outer_cached {
            self.outer
                .clone()
                .cached(StyleRefinement::default().w(px(200.)).h(px(200.)))
                .into_any_element()
        } else {
            div()
                .w(px(200.))
                .h(px(200.))
                .child(self.outer.clone())
                .into_any_element()
        };
        div()
            .size_full()
            .when(self.underlay, |root| {
                root.child(
                    crate::visual_effect(crate::VisualEffectMaterial::Sidebar)
                        .absolute()
                        .top(px(50.))
                        .left(px(50.))
                        .w(px(100.))
                        .h(px(100.)),
                )
            })
            .child(div().absolute().top_0().left_0().child(outer))
    }
}

#[gpui::test]
fn a_replay_that_paints_a_different_span_makes_nested_views_draw_again(cx: &mut TestAppContext) {
    let inner = cx.new(|_| QuadChild);
    let outer = cx.new(|_| GlassGroupOuter { inner });
    let window = cx.open_window(size(px(400.), px(400.)), {
        let outer = outer.clone();
        move |_, _| GlassGroupRoot {
            outer,
            underlay: false,
            outer_cached: true,
        }
    });
    let platform_window = cx.test_window(window.into());
    platform_window.set_composites_liquid_glass(true);
    platform_window.set_composites_visual_effects(true);
    let set = |cx: &mut TestAppContext, underlay: bool, outer_cached: bool, refresh: bool| {
        cx.update_window(window.into(), |root, window, cx| {
            if refresh {
                window.set_background_appearance(crate::WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            }
            root.downcast::<GlassGroupRoot>()
                .expect("root")
                .update(cx, |root, cx| {
                    root.underlay = underlay;
                    root.outer_cached = outer_cached;
                    cx.notify();
                });
            window.draw(cx).clear(cx);
        })
        .expect("draw");
    };
    set(cx, false, true, true);
    set(cx, true, true, false);
    set(cx, true, false, false);
    let inner_quads = window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x5500aa));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .count()
        })
        .expect("read quads");
    assert_eq!(inner_quads, 1, "the nested view paints exactly once");
}

struct ChainLink {
    next: Option<Entity<ChainLink>>,
}

impl Render for ChainLink {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x010203))
            .when_some(self.next.clone(), |link, next| {
                link.child(next.cached(StyleRefinement::default().size_full()))
            })
    }
}

#[gpui::test]
fn nested_cache_bookkeeping_grows_with_the_number_of_views(cx: &mut TestAppContext) {
    const DEPTH: usize = 100;
    let mut next = None;
    for _ in 0..DEPTH {
        let link = cx.new(|_| ChainLink { next: next.take() });
        next = Some(link);
    }
    let top = next.expect("a chain");
    let window = cx.open_window(size(px(100.), px(100.)), {
        let top = top.clone();
        move |_, _| ProbeHolder {
            top: px(0.),
            child: top.into(),
        }
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    let recorded = window
        .update(cx, |_, window, _| {
            window
                .rendered_frame
                .element_states
                .values()
                .filter_map(|state| {
                    state
                        .inner
                        .downcast_ref::<Option<super::ViewElementState>>()
                })
                .filter_map(Option::as_ref)
                .map(|state| state.nested_views.len())
                .sum::<usize>()
        })
        .expect("read states");
    assert!(
        recorded < DEPTH,
        "a chain of {DEPTH} cached views records {recorded} nested entries"
    );
}

fn fading_glass_group(top: f32) -> crate::Div {
    div()
        .absolute()
        .top(px(top))
        .left_0()
        .w(px(100.))
        .h(px(100.))
        .opacity(0.5)
        .opacity_group()
        .child(
            crate::canvas(
                |_, _, _| {},
                |bounds, _, window, _| {
                    let scaled = bounds.scale(window.scale_factor());
                    window.next_frame.scene.insert_liquid_glass_with_fallback(
                        crate::LiquidGlassRegion {
                            id: 7,
                            order: 0,
                            bounds: scaled,
                            content_mask: scaled,
                            corner_radius: ScaledPixels(0.),
                            tint: None,
                            style: Default::default(),
                            group_id: None,
                            alpha: 0.7,
                            triangle: None,
                        },
                        Vec::new(),
                    );
                },
            )
            .absolute()
            .inset_0(),
        )
}

struct TwoGroupOuter {
    inner: Entity<QuadChild>,
}

impl Render for TwoGroupOuter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(fading_glass_group(0.))
            .child(
                div().absolute().top(px(150.)).left_0().child(
                    self.inner
                        .clone()
                        .cached(StyleRefinement::default().w(px(100.)).h(px(40.))),
                ),
            )
            .child(fading_glass_group(250.))
    }
}

struct TwoGroupRoot {
    outer: Entity<TwoGroupOuter>,
    underlay_top: f32,
    outer_cached: bool,
}

impl Render for TwoGroupRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let outer = if self.outer_cached {
            self.outer
                .clone()
                .cached(StyleRefinement::default().w(px(200.)).h(px(400.)))
                .into_any_element()
        } else {
            div()
                .w(px(200.))
                .h(px(400.))
                .child(self.outer.clone())
                .into_any_element()
        };
        div()
            .size_full()
            .child(
                crate::visual_effect(crate::VisualEffectMaterial::Sidebar)
                    .absolute()
                    .top(px(self.underlay_top))
                    .left(px(50.))
                    .w(px(100.))
                    .h(px(100.)),
            )
            .child(div().absolute().top_0().left_0().child(outer))
    }
}

#[gpui::test]
fn a_replay_that_moves_ops_between_groups_keeps_nested_views_on_their_own_ops(
    cx: &mut TestAppContext,
) {
    let inner = cx.new(|_| QuadChild);
    let outer = cx.new(|_| TwoGroupOuter { inner });
    let window = cx.open_window(size(px(400.), px(500.)), {
        let outer = outer.clone();
        move |_, _| TwoGroupRoot {
            outer,
            underlay_top: 300.,
            outer_cached: true,
        }
    });
    let platform_window = cx.test_window(window.into());
    platform_window.set_composites_liquid_glass(true);
    platform_window.set_composites_visual_effects(true);
    let set = |cx: &mut TestAppContext, underlay_top: f32, outer_cached: bool, refresh: bool| {
        cx.update_window(window.into(), |root, window, cx| {
            if refresh {
                window.set_background_appearance(crate::WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            }
            root.downcast::<TwoGroupRoot>()
                .expect("root")
                .update(cx, |root, cx| {
                    root.underlay_top = underlay_top;
                    root.outer_cached = outer_cached;
                    cx.notify();
                });
            window.draw(cx).clear(cx);
        })
        .expect("draw");
    };
    set(cx, 300., true, true);
    set(cx, 50., true, false);
    set(cx, 50., false, false);
    let inner_quads = window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x5500aa));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .map(|quad| quad.bounds)
                .collect::<Vec<_>>()
        })
        .expect("read quads");
    assert_eq!(
        inner_quads,
        vec![device(Bounds::new(
            point(px(0.), px(150.)),
            size(px(100.), px(40.))
        ))]
    );
}

#[gpui::test]
fn a_view_first_drawn_as_the_generation_wraps_is_never_taken_for_painted(cx: &mut TestAppContext) {
    let lead = cx.new(|_| NestedLead {
        lines: 0,
        text: false,
    });
    let child = cx.new(|_| QuadChild);
    let window = cx.open_window(size(px(400.), px(400.)), {
        let (lead, child) = (lead.clone(), child.clone());
        move |_, _| HiddenParentRoot {
            lead,
            child,
            hidden: true,
        }
    });
    cx.update_window(window.into(), |root, window, cx| {
        window.rendered_frame.generation = u64::MAX;
        root.downcast::<HiddenParentRoot>()
            .expect("root")
            .update(cx, |_, cx| cx.notify());
        window.refresh();
        window.draw(cx).clear(cx);
        assert_ne!(window.rendered_frame.generation, 0);
    })
    .expect("draw");
    cx.update_window(window.into(), |root, window, cx| {
        root.downcast::<HiddenParentRoot>()
            .expect("root")
            .update(cx, |root, cx| {
                root.hidden = false;
                cx.notify();
            });
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    let child_quads = window
        .update(cx, |_, window, _| {
            let color = crate::Background::from(rgb(0x5500aa));
            window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background == color)
                .count()
        })
        .expect("read quads");
    assert_eq!(child_quads, 1, "a view never painted paints once it shows");
}

#[gpui::test]
fn capture_scene_snapshot_does_not_corrupt_cached_view_paint_ranges(cx: &mut TestAppContext) {
    struct SnapshotWrapper {
        child: Entity<QuadChild>,
        capture: bool,
    }
    impl Render for SnapshotWrapper {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let child = self.child.clone();
            let capture = self.capture;
            div()
                .size_full()
                .child(div().h(px(20.)).w(px(20.)).bg(rgb(0x111111)))
                .child(div().h(px(20.)).w(px(20.)).bg(rgb(0x222222)))
                .child(
                    crate::canvas(
                        move |bounds, window, cx| {
                            let mut el = child
                                .cached(StyleRefinement::default().w(px(100.)).h(px(40.)))
                                .into_any_element();
                            el.layout_as_root(crate::Size::from(bounds.size), window, cx);
                            if capture {
                                let (_, dropped_deferred) = window.prepaint_inert_for_snapshot(
                                    Bounds::new(point(px(0.), px(0.)), bounds.size),
                                    |window| el.prepaint_at(point(px(0.), px(0.)), window, cx),
                                );
                                assert!(!dropped_deferred);
                            } else {
                                el.prepaint_at(bounds.origin, window, cx);
                            }
                            el
                        },
                        move |bounds, mut el, window, cx| {
                            if capture {
                                let snap = window.capture_scene_snapshot(
                                    Bounds::new(point(px(0.), px(0.)), bounds.size),
                                    |window| el.paint(window, cx),
                                );
                                window.replay_scene_snapshot_translated(
                                    &snap,
                                    bounds.origin,
                                    window.content_mask().bounds,
                                );
                            } else {
                                el.paint(window, cx);
                            }
                        },
                    )
                    .w(px(100.))
                    .h(px(40.)),
                )
        }
    }

    let child = cx.new(|_| QuadChild);
    let window = cx.open_window(size(px(300.), px(300.)), {
        let child = child.clone();
        move |_, _| SnapshotWrapper {
            child,
            capture: false,
        }
    });
    for capture in [false, true, false, false] {
        cx.update_window(window.into(), |root, window, cx| {
            root.downcast::<SnapshotWrapper>()
                .expect("root")
                .update(cx, |root, cx| {
                    root.capture = capture;
                    cx.notify();
                });
            window.draw(cx).clear(cx);
        })
        .expect("draw");
        let count = window
            .update(cx, |_, window, _| {
                let color = crate::Background::from(rgb(0x5500aa));
                window
                    .rendered_frame
                    .scene
                    .quads
                    .iter()
                    .filter(|quad| quad.background == color)
                    .count()
            })
            .expect("quads");
        assert_eq!(count, 1);
    }
}

#[crate::test]
fn prepaint_inert_for_snapshot_reports_dropped_deferred_draws(cx: &mut TestAppContext) {
    let saw_dropped = Rc::new(Cell::new(false));
    struct DeferredWrapper {
        saw_dropped: Rc<Cell<bool>>,
    }
    impl Render for DeferredWrapper {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let saw_dropped = self.saw_dropped.clone();
            crate::canvas(
                move |bounds, window, cx| {
                    let mut el = div()
                        .size_full()
                        .child(crate::deferred(
                            div().w(px(20.)).h(px(20.)).bg(rgb(0xaa0055)),
                        ))
                        .into_any_element();
                    el.layout_as_root(crate::Size::from(bounds.size), window, cx);
                    let (_, dropped) = window.prepaint_inert_for_snapshot(
                        Bounds::new(point(px(0.), px(0.)), bounds.size),
                        |window| el.prepaint_at(point(px(0.), px(0.)), window, cx),
                    );
                    saw_dropped.set(dropped);
                    el
                },
                |_, _, _, _| {},
            )
            .w(px(100.))
            .h(px(40.))
        }
    }
    let window = cx.open_window(size(px(300.), px(300.)), {
        let saw_dropped = saw_dropped.clone();
        move |_, _| DeferredWrapper { saw_dropped }
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    assert!(saw_dropped.get());
}

struct CachedGlassTile {
    paints: Rc<Cell<usize>>,
}

impl Render for CachedGlassTile {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let paints = self.paints.clone();
        div().size_full().child(
            crate::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    paints.set(paints.get() + 1);
                    window.paint_liquid_glass(crate::PaintLiquidGlass {
                        id: Some(7),
                        bounds,
                        corner_radius: px(0.),
                        tint: None,
                        style: crate::LiquidGlassStyle::Regular,
                        group_id: None,
                        alpha: 1.,
                        triangle: None,
                    });
                },
            )
            .size_full(),
        )
    }
}

struct FadingCardRoot {
    tile: Entity<CachedGlassTile>,
    opacity: f32,
    fill: crate::Rgba,
}

impl Render for FadingCardRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(200.))
                .h(px(100.))
                .opacity(self.opacity)
                .opacity_group()
                .child(
                    div().size_full().bg(self.fill).child(
                        self.tile
                            .clone()
                            .cached(StyleRefinement::default().w(px(100.)).h(px(40.))),
                    ),
                ),
        )
    }
}

#[gpui::test]
fn a_cached_glass_replayed_into_a_card_that_starts_fading_stays_native_on_an_opaque_card(
    cx: &mut TestAppContext,
) {
    assert_eq!(
        replayed_into_fading_card(cx, rgb(0x262626)),
        (1, false),
        "the replayed tile stays native glass, backed by the card it sits on"
    );
}

#[gpui::test]
fn a_cached_glass_replayed_into_a_translucent_card_that_starts_fading_is_frost(
    cx: &mut TestAppContext,
) {
    assert_eq!(
        replayed_into_fading_card(cx, crate::rgba(0x26262680)),
        (0, true),
        "a card with no solid fill to back the glass shows the tile as frost while it fades"
    );
}

fn replayed_into_fading_card(cx: &mut TestAppContext, fill: crate::Rgba) -> (usize, bool) {
    let paints = Rc::new(Cell::new(0));
    let tile = cx.new({
        let paints = paints.clone();
        move |_| CachedGlassTile { paints }
    });
    let window = cx.open_window(size(px(400.), px(300.)), move |_, _| FadingCardRoot {
        tile,
        opacity: 1.,
        fill,
    });
    let platform_window = cx.test_window(window.into());
    platform_window.set_composites_liquid_glass(true);
    let draw = |cx: &mut TestAppContext, opacity: f32, refresh: bool| {
        cx.update_window(window.into(), |root, window, cx| {
            if refresh {
                window.set_background_appearance(crate::WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            }
            root.downcast::<FadingCardRoot>()
                .expect("root")
                .update(cx, |root, cx| {
                    root.opacity = opacity;
                    cx.notify();
                });
            window.draw(cx).clear(cx);
        })
        .expect("draw");
    };
    let glass = |cx: &mut TestAppContext| {
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                let native = scene.liquid_glass_regions.len();
                let tile = Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(100.), px(40.)),
                }
                .scale(window.scale_factor());
                let frosted = scene.groups.iter().any(|group| {
                    group
                        .content
                        .borrow()
                        .quads
                        .iter()
                        .any(|quad| quad.bounds == tile)
                });
                (native, frosted)
            })
            .expect("read scene")
    };
    draw(cx, 1., true);
    draw(cx, 1., false);
    assert_eq!(glass(cx), (1, false), "the tile is native glass at rest");
    let painted_at_rest = paints.get();
    draw(cx, 0.99, false);
    assert_eq!(
        paints.get(),
        painted_at_rest,
        "only the card changed, so the tile is replayed from its cache"
    );
    glass(cx)
}
