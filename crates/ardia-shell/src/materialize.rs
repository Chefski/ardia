use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Refineable, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, div, px,
};
use serde_json::{Value as JsonValue, json};

use crate::runtime::EventSink;
use crate::snapshot::{MAX_DEPTH, Node, NodeKind, Snapshot};
use crate::style::{CompiledStyle, ThemePalette, sanitize_px};
use crate::widgets::{NativeWidgetRegistry, WidgetContext, WidgetEmitter};

pub struct Materializer<'a> {
    pub snapshot: &'a Arc<Snapshot>,
    pub widgets: &'a NativeWidgetRegistry,
    pub palette: &'a ThemePalette,
    pub sink: &'a EventSink,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaterializeStats {
    pub elements: u32,
    pub skipped: u32,
}

impl Materializer<'_> {
    pub fn build(&self, window: &mut Window, cx: &mut App) -> (AnyElement, MaterializeStats) {
        let mut stats = MaterializeStats::default();
        let element = if self.snapshot.nodes.is_empty() {
            div().into_any_element()
        } else {
            self.node(0, 0, &mut stats, window, cx)
        };
        (element, stats)
    }

    fn node(
        &self,
        index: u32,
        depth: usize,
        stats: &mut MaterializeStats,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(node) = self.snapshot.nodes.get(index as usize) else {
            stats.skipped += 1;
            return div().into_any_element();
        };
        if depth > MAX_DEPTH {
            stats.skipped += 1;
            return div().into_any_element();
        }
        stats.elements += 1;
        let style = self.snapshot.style(node).map(Arc::as_ref);
        match &node.kind {
            NodeKind::Div => self.div(index, node, style, depth, stats, window, cx),
            NodeKind::Text(text) => text.clone().into_any_element(),
            NodeKind::Svg(path) => {
                let mut element = gpui::svg().path(path.clone()).size(px(16.0));
                if let Some(style) = style {
                    element.style().refine(&style.base);
                }
                element.into_any_element()
            }
            NodeKind::Image(source) => {
                let mut element = gpui::img(source.clone());
                if let Some(style) = style {
                    element.style().refine(&style.base);
                }
                element.into_any_element()
            }
            NodeKind::Widget(widget) => {
                let id = self.element_id(index, node);
                let emitter =
                    WidgetEmitter::new(self.sink.clone(), self.snapshot.generation, &widget.events);
                match self.widgets.get(&widget.name) {
                    Some(native) => self.guarded(&widget.name, || {
                        native.render(
                            WidgetContext {
                                view: self.sink.view(),
                                id,
                                props: &widget.props,
                                style,
                                palette: self.palette,
                                emitter,
                            },
                            window,
                            cx,
                        )
                    }),
                    None => self.placeholder(format!("Unknown widget <{}>", widget.name)),
                }
            }
            NodeKind::Slot(name) => match self.widgets.slot(name) {
                Some(content) => {
                    let id = self.element_id(index, node);
                    let emitter =
                        WidgetEmitter::new(self.sink.clone(), self.snapshot.generation, &[]);
                    self.guarded(name, || {
                        content.render(
                            WidgetContext {
                                view: self.sink.view(),
                                id,
                                props: &JsonValue::Null,
                                style,
                                palette: self.palette,
                                emitter,
                            },
                            window,
                            cx,
                        )
                    })
                }
                None => div().into_any_element(),
            },
        }
    }

    fn guarded(&self, name: &SharedString, render: impl FnOnce() -> AnyElement) -> AnyElement {
        match catch_unwind(AssertUnwindSafe(render)) {
            Ok(element) => element,
            Err(_) => {
                log::error!(target: "ardia_shell", "native widget {name} panicked while rendering");
                self.placeholder(format!("<{name}> failed to render"))
            }
        }
    }

    fn placeholder(&self, message: String) -> AnyElement {
        let mut element = div().px(px(6.0)).py(px(2.0)).rounded(px(4.0)).text_xs();
        if let Some(color) = self.palette.get("danger") {
            element = element.text_color(color).border_1().border_color(color);
        }
        element.child(message).into_any_element()
    }

    fn element_id(&self, index: u32, node: &Node) -> ElementId {
        match &node.key {
            Some(key) => ElementId::Name(key.clone()),
            None => {
                ElementId::NamedInteger(SharedString::new_static("shell-node"), u64::from(index))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn div(
        &self,
        index: u32,
        node: &Node,
        style: Option<&CompiledStyle>,
        depth: usize,
        stats: &mut MaterializeStats,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = div();
        if let Some(style) = style {
            element.style().refine(&style.base);
            if let Some(hover) = &style.hover {
                let hover = hover.clone();
                element = element.hover(move |base| refined(base, &hover));
            }
        }
        for child in &node.children {
            if *child <= index {
                stats.skipped += 1;
                continue;
            }
            element = element.child(self.node(*child, depth + 1, stats, window, cx));
        }
        let handlers = node.handlers;
        let generation = self.snapshot.generation;
        if let Some(handler) = handlers.mouse_down {
            let sink = self.sink.clone();
            element =
                element.on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
                    sink.send(
                        generation,
                        handler,
                        &mouse_payload(event.position, event.modifiers, Some(event.click_count)),
                    );
                });
        }
        if let Some(handler) = handlers.mouse_up {
            let sink = self.sink.clone();
            element = element.on_mouse_up(MouseButton::Left, move |event: &MouseUpEvent, _, _| {
                sink.send(
                    generation,
                    handler,
                    &mouse_payload(event.position, event.modifiers, Some(event.click_count)),
                );
            });
        }
        if let Some(handler) = handlers.mouse_move {
            let sink = self.sink.clone();
            element = element.on_mouse_move(move |event: &MouseMoveEvent, _, _| {
                sink.send(
                    generation,
                    handler,
                    &mouse_payload(event.position, event.modifiers, None),
                );
            });
        }
        if let Some(handler) = handlers.scroll {
            let sink = self.sink.clone();
            element = element.on_scroll(move |event: &ScrollEvent, _, _| {
                let (dx, dy, unit) = match event.delta {
                    ScrollDelta::Pixels(delta) => {
                        (f32::from(delta.x), f32::from(delta.y), "pixels")
                    }
                    ScrollDelta::Lines(delta) => (delta.x, delta.y, "lines"),
                };
                sink.send(
                    generation,
                    handler,
                    &json!({ "dx": finite(dx), "dy": finite(dy), "unit": unit }),
                );
            });
        }
        let needs_id = handlers.any_stateful() || style.is_some_and(|style| style.needs_id);
        if !needs_id {
            return element.into_any_element();
        }
        let mut element = element.id(self.element_id(index, node));
        if let Some(active) = style.and_then(|style| style.active.clone()) {
            element = element.active(move |base| refined(base, &active));
        }
        if let Some(handler) = handlers.click {
            let sink = self.sink.clone();
            element = element.on_click(move |event: &ClickEvent, _, _| {
                let count = match event {
                    ClickEvent::Mouse(mouse) => Some(mouse.down.click_count),
                    _ => None,
                };
                sink.send(
                    generation,
                    handler,
                    &mouse_payload(event.position(), event.modifiers(), count),
                );
            });
        }
        if let Some(handler) = handlers.hover {
            let sink = self.sink.clone();
            element = element.on_hover(move |hovered: &bool, _, _| {
                sink.send(generation, handler, &json!({ "hovered": *hovered }));
            });
        }
        element.into_any_element()
    }
}

fn refined(mut base: StyleRefinement, extra: &StyleRefinement) -> StyleRefinement {
    base.refine(extra);
    base
}

fn finite(value: f32) -> f32 {
    sanitize_px(value).unwrap_or(0.0)
}

pub fn modifiers_payload(modifiers: Modifiers) -> JsonValue {
    json!({
        "shift": modifiers.shift,
        "control": modifiers.control,
        "alt": modifiers.alt,
        "platform": modifiers.platform,
    })
}

fn mouse_payload(
    position: Point<Pixels>,
    modifiers: Modifiers,
    clicks: Option<usize>,
) -> JsonValue {
    json!({
        "x": finite(f32::from(position.x)),
        "y": finite(f32::from(position.y)),
        "clickCount": clicks.unwrap_or(0),
        "modifiers": modifiers_payload(modifiers),
    })
}
