use ardia_state::model::EffectiveLayout;
use ardia_theme::layout::{PageFrame, lights, sidebar, tab_strip, toolbar};

pub use ardia_theme::layout::DEFAULT_WINDOW_CORNER_RADIUS as WINDOW_CORNER_RADIUS;

pub const ARC_FIELD_ROW: f32 = 34.0;
pub const ARC_FIELD_GAP: f32 = 6.0;
pub const PEEK_OVERRUN: f32 = 12.0;
pub const RESIZE_HANDLE: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutInput {
    pub width: f32,
    pub height: f32,
    pub layout: EffectiveLayout,
    pub inset: f32,
    pub sidebar_width: f32,
    pub trailing: bool,
    pub dock: f32,
    pub peek: f32,
    pub compact: bool,
    pub full_screen: bool,
    pub page_full_screen: bool,
    pub has_sidebar: bool,
    pub field_hidden: bool,
    pub window_radius: f32,
    pub window_edge_radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeLayout {
    pub layout: EffectiveLayout,
    pub width: f32,
    pub height: f32,
    pub window_radius: f32,
    pub window_edge_radius: f32,
    pub frame: PageFrame,
    pub sidebar: Option<Rect>,
    pub sidebar_width: f32,
    pub trailing: bool,
    pub sidebar_field: bool,
    pub header: f32,
    pub first_row_top: f32,
    pub card: Rect,
    pub(crate) undocked_card_width: f32,
    pub toolbar: f32,
    pub strip: Option<Rect>,
    pub lights: Option<[f32; 2]>,
    pub controls: Option<[f32; 2]>,
    pub peek: Option<Rect>,
    pub edge_band: f32,
    pub resize: Option<Rect>,
}

impl ChromeLayout {
    pub fn page(&self) -> Rect {
        Rect::new(
            self.card.x,
            self.card.y + self.toolbar,
            self.card.w,
            (self.card.h - self.toolbar).max(0.0),
        )
    }

    pub(crate) fn reserve_side_panel_room(&mut self, room: f32) {
        self.card.w = (self.card.w - room).max(0.0);
        self.undocked_card_width = (self.undocked_card_width - room).max(0.0);
    }

    pub(crate) fn native_page(&self, dock_sliding: bool) -> Rect {
        let page = self.page();
        let width = self.undocked_card_width;
        if dock_sliding && self.layout != EffectiveLayout::TopStrip && width > page.w {
            Rect::new(self.frame.inset, page.y, width, page.h)
        } else {
            page
        }
    }

    pub fn resting_peek(&self) -> Rect {
        resting_peek(
            self.frame,
            self.width,
            self.height,
            self.sidebar_width,
            self.trailing,
        )
    }

    pub fn peek_shown(&self) -> f32 {
        let Some(peek) = self.peek else {
            return 0.0;
        };
        let rest = self.resting_peek().x;
        let travel = peek.w + PEEK_OVERRUN;
        if travel <= 0.0 {
            return 1.0;
        }
        (1.0 - (peek.x - rest).abs() / travel).clamp(0.0, 1.0)
    }

    pub fn floating_band(&self) -> Option<Rect> {
        let peek = self.peek?;
        Some(if self.trailing {
            let left = peek.x.min(self.width);
            Rect::new(left, 0.0, (self.width - left).max(0.0), self.height)
        } else {
            Rect::new(0.0, 0.0, peek.right().max(0.0), self.height)
        })
    }

    pub fn sidebar_shows_address(&self) -> bool {
        self.layout == EffectiveLayout::ArcSidebar
    }

    pub fn shown_sidebar(&self) -> Option<Rect> {
        self.sidebar.or(self.peek)
    }

    pub fn shows_strip_peek(&self, page_full_screen: bool) -> bool {
        self.layout == EffectiveLayout::TopStrip && self.strip.is_none() && !page_full_screen
    }
}

fn resting_peek(
    frame: PageFrame,
    width: f32,
    height: f32,
    sidebar_width: f32,
    trailing: bool,
) -> Rect {
    let gap = frame.peek;
    let x = if trailing {
        width - gap.left - sidebar_width
    } else {
        gap.left
    };
    Rect::new(x, gap.top, sidebar_width, height - gap.top - gap.bottom)
}

pub fn window_corner_in(measured: Option<crate::host::WindowCorner>) -> crate::host::WindowCorner {
    let plausible = |radius: f32| radius.is_finite() && radius >= 0.0;
    let corner = measured
        .filter(|corner| plausible(corner.current) && plausible(corner.windowed))
        .unwrap_or(crate::host::WindowCorner::same(WINDOW_CORNER_RADIUS));
    let scale = crate::scale::current();
    crate::host::WindowCorner {
        current: corner.current / scale,
        windowed: corner.windowed / scale,
    }
}

fn ease(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

pub fn chrome_layout(input: LayoutInput) -> ChromeLayout {
    if !input.page_full_screen {
        return docked_layout(input);
    }
    let mut out = docked_layout(LayoutInput {
        inset: 0.0,
        dock: 0.0,
        page_full_screen: false,
        ..input
    });
    out.card = Rect::new(0.0, 0.0, out.width, out.height);
    out.toolbar = 0.0;
    out.strip = None;
    out.sidebar = None;
    out.lights = None;
    out.controls = None;
    out
}

fn docked_layout(input: LayoutInput) -> ChromeLayout {
    let width = input.width.max(1.0);
    let height = input.height.max(1.0);
    let window_radius = input.window_radius.max(0.0);
    let window_edge_radius = input.window_edge_radius.max(0.0);
    let frame = PageFrame::concentric(input.inset, window_radius);
    let inset = frame.inset;
    let row = toolbar::row(input.compact);
    let sidebar_width = input.sidebar_width.max(0.0);
    let arc = input.layout == EffectiveLayout::ArcSidebar;
    let sidebar_field = arc && !input.field_hidden;
    let lights_y = lights::center(inset, input.compact)[1];
    let header = if arc {
        sidebar::HEADER
    } else {
        sidebar::header_of(false, lights_y)
    };
    let first_row_top = if sidebar_field {
        sidebar::first_row_top(true, lights_y) + ARC_FIELD_ROW + ARC_FIELD_GAP
            - (sidebar::PINNED_TOP - sidebar::HEADER)
    } else if arc {
        sidebar::first_row_top(true, lights_y)
    } else {
        sidebar::first_row_top(false, lights_y)
    };
    if input.layout == EffectiveLayout::TopStrip || !input.has_sidebar {
        let top = if input.layout == EffectiveLayout::TopStrip && input.has_sidebar {
            tab_strip::CARD_TOP
        } else {
            inset
        };
        let card = Rect::new(inset, top, width - 2.0 * inset, height - top - inset);
        let strip = (input.layout == EffectiveLayout::TopStrip && input.has_sidebar)
            .then(|| Rect::new(0.0, 0.0, width, tab_strip::CARD_TOP));
        return ChromeLayout {
            layout: input.layout,
            width,
            height,
            window_radius,
            window_edge_radius,
            frame,
            sidebar: None,
            sidebar_width,
            trailing: false,
            sidebar_field,
            header,
            first_row_top,
            card,
            undocked_card_width: card.w,
            toolbar: row.height,
            strip,
            lights: strip
                .filter(|_| !input.full_screen)
                .map(|_| lights::TOP_STRIP_CENTER),
            controls: strip.map(|_| lights::TOP_STRIP_CENTER),
            peek: None,
            edge_band: frame.edge_watch_band(),
            resize: None,
        };
    }
    let dock = ease(input.dock);
    let peek = ease(input.peek);
    let docked_left = frame.card_left_at(dock, sidebar_width);
    let (card_x, card_right) = if input.trailing {
        (inset, width - docked_left)
    } else {
        (docked_left, width - inset)
    };
    let card = Rect::new(
        card_x,
        inset,
        (card_right - card_x).max(0.0),
        height - 2.0 * inset,
    );
    let offset = (1.0 - dock) * sidebar_width;
    let sidebar_rect = (dock > 0.0).then(|| {
        if input.trailing {
            Rect::new(width - sidebar_width + offset, 0.0, sidebar_width, height)
        } else {
            Rect::new(-offset, 0.0, sidebar_width, height)
        }
    });
    let lights_center = if arc {
        lights::ARC_CENTER
    } else {
        lights::center(inset, input.compact)
    };
    let mut light_spot = sidebar_rect.map(|rect| [rect.x + lights_center[0], lights_center[1]]);
    let peek_rect = (dock < 1.0 && peek > 0.0).then(|| {
        let rest = resting_peek(frame, width, height, sidebar_width, input.trailing);
        let shift = (1.0 - peek) * (sidebar_width + PEEK_OVERRUN);
        Rect {
            x: if input.trailing {
                rest.x + shift
            } else {
                rest.x - shift
            },
            ..rest
        }
    });
    if let Some(rect) = peek_rect
        && light_spot.is_none()
    {
        light_spot = Some([rect.x + lights_center[0], rect.y + lights_center[1]]);
    }
    let resize = sidebar_rect
        .filter(|_| dock >= 1.0)
        .or(peek_rect.filter(|_| peek >= 1.0))
        .map(|rect| {
            let edge = if input.trailing { rect.x } else { rect.right() };
            Rect::new(
                edge - RESIZE_HANDLE / 2.0,
                rect.y + sidebar::HEADER,
                RESIZE_HANDLE,
                (rect.h - sidebar::HEADER).max(0.0),
            )
        });
    let reachable_spot =
        light_spot.filter(|spot| spot[0] > -lights::REACH && spot[0] < width + lights::REACH);
    let visible_lights = reachable_spot.filter(|_| !input.full_screen);
    ChromeLayout {
        layout: input.layout,
        width,
        height,
        window_radius,
        window_edge_radius,
        frame,
        sidebar: sidebar_rect,
        sidebar_width,
        trailing: input.trailing,
        sidebar_field,
        header,
        first_row_top,
        card,
        undocked_card_width: (width - 2.0 * inset).max(0.0),
        toolbar: if arc { 0.0 } else { row.height },
        strip: None,
        lights: visible_lights,
        controls: reachable_spot,
        peek: peek_rect,
        edge_band: frame.edge_watch_band(),
        resize,
    }
}

pub fn little_ardia_layout(width: f32, height: f32, inset: f32) -> (Rect, [f32; 2]) {
    let bar = ardia_theme::layout::LITTLE_ARDIA_BAR_HEIGHT;
    (
        Rect::new(
            inset,
            bar,
            (width - 2.0 * inset).max(0.0),
            (height - bar - inset).max(0.0),
        ),
        lights::LITTLE_ARDIA_CENTER,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameDragStrip {
    pub id: &'static str,
    pub rect: Rect,
}

fn push_strip(out: &mut Vec<FrameDragStrip>, id: &'static str, rect: Rect) {
    if rect.w > 0.0 && rect.h > 0.0 {
        out.push(FrameDragStrip { id, rect });
    }
}

pub fn frame_drag_rects(
    layout: &ChromeLayout,
    full_screen: bool,
    page_full_screen: bool,
) -> Vec<FrameDragStrip> {
    if full_screen || page_full_screen {
        return Vec::new();
    }
    let inset = layout.frame.inset;
    let w = layout.width;
    let h = layout.height;
    if inset <= 0.0 || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let (top_span, bottom_span, has_left, has_right) = match layout.sidebar {
        Some(sb) if layout.trailing => {
            let x1 = sb.x.clamp(0.0, w);
            let bottom_x1 = layout.resize.map_or(x1, |r| r.x).min(x1).clamp(0.0, w);
            ((0.0, x1), (0.0, bottom_x1), true, false)
        }
        Some(sb) => {
            let x0 = sb.right().clamp(0.0, w);
            let bottom_x0 = layout
                .resize
                .map_or(x0, |r| r.right())
                .max(x0)
                .clamp(0.0, w);
            ((x0, w), (bottom_x0, w), false, true)
        }
        None => ((0.0, w), (0.0, w), true, true),
    };
    let top_y = layout.card.y.clamp(0.0, h);
    let bottom_y = layout.card.bottom().clamp(top_y, h);
    let side_h = (bottom_y - top_y).max(0.0);
    let mut out = Vec::with_capacity(4);
    if layout.strip.is_none() {
        push_strip(
            &mut out,
            "window-frame-drag-top",
            Rect::new(top_span.0, 0.0, (top_span.1 - top_span.0).max(0.0), top_y),
        );
    }
    push_strip(
        &mut out,
        "window-frame-drag-bottom",
        Rect::new(
            bottom_span.0,
            bottom_y,
            (bottom_span.1 - bottom_span.0).max(0.0),
            (h - bottom_y).max(0.0),
        ),
    );
    if has_left {
        let left_w = layout.card.x.clamp(0.0, w);
        push_strip(
            &mut out,
            "window-frame-drag-left",
            Rect::new(0.0, top_y, left_w, side_h),
        );
    }
    if has_right {
        let right_w = inset.min(w);
        push_strip(
            &mut out,
            "window-frame-drag-right",
            Rect::new((w - right_w).max(0.0), top_y, right_w, side_h),
        );
    }
    out
}

pub fn little_ardia_frame_drag_rects(
    width: f32,
    height: f32,
    card: Rect,
    full_screen: bool,
) -> Vec<FrameDragStrip> {
    if full_screen || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let top_y = card.y.clamp(0.0, height);
    let bottom_y = card.bottom().clamp(top_y, height);
    let side_h = (bottom_y - top_y).max(0.0);
    let mut out = Vec::with_capacity(3);
    push_strip(
        &mut out,
        "window-frame-drag-bottom",
        Rect::new(0.0, bottom_y, width, (height - bottom_y).max(0.0)),
    );
    push_strip(
        &mut out,
        "window-frame-drag-left",
        Rect::new(0.0, top_y, card.x.clamp(0.0, width), side_h),
    );
    let right_x = card.right().clamp(0.0, width);
    push_strip(
        &mut out,
        "window-frame-drag-right",
        Rect::new(right_x, top_y, (width - right_x).max(0.0), side_h),
    );
    out
}

#[cfg(test)]
pub(crate) fn floating_for_tests(trailing: bool, peek: f32) -> ChromeLayout {
    chrome_layout(LayoutInput {
        width: 1360.0,
        height: 860.0,
        layout: EffectiveLayout::ArcSidebar,
        inset: 8.0,
        sidebar_width: 190.0,
        trailing,
        dock: 0.0,
        peek,
        compact: false,
        full_screen: false,
        page_full_screen: false,
        has_sidebar: true,
        field_hidden: false,
        window_radius: WINDOW_CORNER_RADIUS,
        window_edge_radius: WINDOW_CORNER_RADIUS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(layout: EffectiveLayout, inset: f32) -> LayoutInput {
        LayoutInput {
            width: 1512.0,
            height: 949.0,
            layout,
            inset,
            sidebar_width: 190.0,
            trailing: false,
            dock: 1.0,
            peek: 0.0,
            compact: false,
            full_screen: false,
            page_full_screen: false,
            has_sidebar: true,
            field_hidden: false,
            window_radius: WINDOW_CORNER_RADIUS,
            window_edge_radius: WINDOW_CORNER_RADIUS,
        }
    }

    #[test]
    fn the_page_corner_nests_in_the_measured_window_corner_in_every_layout() {
        for layout in [
            EffectiveLayout::Sidebar,
            EffectiveLayout::ArcSidebar,
            EffectiveLayout::TopStrip,
        ] {
            for (window_radius, inset, radius) in [
                (16.0, 0.0, 0.0),
                (16.0, 1.0, 15.0),
                (16.0, 4.0, 12.0),
                (16.0, 9.0, 7.0),
                (16.0, 12.0, 4.0),
                (26.0, 9.0, 17.0),
                (26.0, 12.0, 14.0),
            ] {
                let laid = chrome_layout(LayoutInput {
                    window_radius,
                    ..input(layout, inset)
                });
                assert_eq!(laid.window_radius, window_radius);
                assert_eq!(
                    laid.frame.radius, radius,
                    "{layout:?} window {window_radius} frame {inset}"
                );
                if inset > 0.0 {
                    assert_eq!(laid.frame.radius + laid.card.y.min(inset), window_radius);
                }
                assert_eq!(laid.frame.peek.radius + laid.frame.peek.left, window_radius);
            }
            let page_full = chrome_layout(LayoutInput {
                page_full_screen: true,
                ..input(layout, 9.0)
            });
            assert_eq!(page_full.frame.radius, 0.0);
            assert_eq!(page_full.card, Rect::new(0.0, 0.0, 1512.0, 949.0));
            let framed_full_screen = chrome_layout(LayoutInput {
                full_screen: true,
                window_radius: 16.0,
                window_edge_radius: 0.0,
                ..input(layout, 9.0)
            });
            assert_eq!(framed_full_screen.frame.radius, 7.0);
            assert_eq!(framed_full_screen.window_edge_radius, 0.0);
        }
    }

    #[test]
    fn the_window_corner_falls_back_to_16_points_and_follows_the_interface_scale() {
        use crate::host::WindowCorner;
        assert_eq!(window_corner_in(None), WindowCorner::same(16.0));
        assert_eq!(
            window_corner_in(Some(WindowCorner {
                current: 0.0,
                windowed: 26.0
            })),
            WindowCorner {
                current: 0.0,
                windowed: 26.0
            }
        );
        assert_eq!(
            window_corner_in(Some(WindowCorner {
                current: f32::NAN,
                windowed: 26.0
            })),
            WindowCorner::same(16.0)
        );
        crate::scale::set(1.25);
        let scaled = window_corner_in(Some(WindowCorner::same(20.0)));
        crate::scale::set(1.0);
        assert_eq!(scaled, WindowCorner::same(16.0));
    }

    #[test]
    fn the_docked_card_matches_the_measured_frames() {
        for (inset, left, radius) in [
            (0.0, 190.0, 0.0),
            (4.0, 190.0, 12.0),
            (5.0, 190.0, 11.0),
            (9.0, 190.0, 7.0),
            (12.0, 193.0, 4.0),
            (18.0, 199.0, 0.0),
        ] {
            let layout = chrome_layout(input(EffectiveLayout::Sidebar, inset));
            assert_eq!(layout.card.x, left, "{inset}");
            assert_eq!(layout.card.y, inset);
            assert_eq!(layout.card.right(), 1512.0 - inset);
            assert_eq!(layout.card.bottom(), 949.0 - inset);
            assert_eq!(layout.frame.radius, radius);
        }
        let layout = chrome_layout(input(EffectiveLayout::Sidebar, 9.0));
        assert_eq!(layout.toolbar, 41.0);
        assert_eq!(layout.header, 46.0);
        assert_eq!(layout.first_row_top, 54.0);
        assert_eq!(layout.lights, Some([25.0, 30.0]));
        assert_eq!(layout.controls, layout.lights);
        assert_eq!(layout.sidebar, Some(Rect::new(0.0, 0.0, 190.0, 949.0)));
        assert!(layout.resize.is_some());
        assert_eq!(layout.page().y, 50.0);
        let mut full = input(EffectiveLayout::Sidebar, 9.0);
        full.full_screen = true;
        let full = chrome_layout(full);
        assert_eq!(full.lights, None, "full screen hides the traffic lights");
        assert_eq!(
            full.controls,
            Some([25.0, 30.0]),
            "full screen keeps the window controls' spot for the menu"
        );
        let mut strip = input(EffectiveLayout::TopStrip, 9.0);
        strip.full_screen = true;
        let strip = chrome_layout(strip);
        assert_eq!(strip.lights, None);
        assert_eq!(strip.controls, Some(lights::TOP_STRIP_CENTER));
    }

    #[test]
    fn a_hidden_sidebar_tucks_the_lights_and_widens_the_card() {
        let mut hidden = input(EffectiveLayout::Sidebar, 9.0);
        hidden.dock = 0.0;
        let layout = chrome_layout(hidden);
        assert_eq!(layout.card.x, 9.0);
        assert_eq!(layout.sidebar, None);
        assert_eq!(layout.lights, None);
        assert_eq!(layout.peek, None);
        hidden.peek = 1.0;
        let peeking = chrome_layout(hidden);
        let peek = peeking.peek.expect("a peek");
        assert_eq!((peek.x, peek.y, peek.w), (9.0, 9.0, 190.0));
        assert_eq!(peek.bottom(), 940.0);
        assert_eq!(peeking.lights, Some([34.0, 39.0]));
        assert_eq!(peeking.card.x, 9.0);
        hidden.peek = 0.5;
        let half = chrome_layout(hidden);
        let half_peek = half.peek.expect("a peek");
        assert_eq!(half_peek.x, 9.0 - 0.5 * (190.0 + PEEK_OVERRUN));
        assert_eq!(half.lights, Some([half_peek.x + 25.0, 39.0]));
        assert!((half.peek_shown() - 0.5).abs() < 1e-4);
        assert_eq!(peeking.peek_shown(), 1.0);
        hidden.peek = 0.0001;
        let tucked = chrome_layout(hidden);
        assert!(tucked.peek.expect("a peek").right() < 0.0);
    }

    #[test]
    fn the_peeking_lights_ride_inside_the_panel_corner() {
        let mut arc = input(EffectiveLayout::ArcSidebar, 4.0);
        arc.dock = 0.0;
        arc.peek = 1.0;
        let layout = chrome_layout(arc);
        let peek = layout.peek.expect("a peek");
        assert_eq!(
            layout.lights,
            Some([
                peek.x + lights::ARC_CENTER[0],
                peek.y + lights::ARC_CENTER[1]
            ])
        );
        arc.trailing = true;
        let trailing = chrome_layout(arc);
        let peek = trailing.peek.expect("a peek");
        let docked = chrome_layout(LayoutInput {
            dock: 1.0,
            peek: 0.0,
            ..arc
        });
        let docked_sidebar = docked.sidebar.expect("docked");
        let docked_lights = docked.lights.expect("docked lights");
        assert_eq!(docked_lights[0] - docked_sidebar.x, lights::ARC_CENTER[0]);
        assert_eq!(
            trailing.lights,
            Some([
                peek.x + (docked_lights[0] - docked_sidebar.x),
                peek.y + docked_lights[1]
            ])
        );
        arc.full_screen = true;
        arc.trailing = false;
        assert_eq!(chrome_layout(arc).lights, None);
    }

    #[test]
    fn the_top_strip_and_arc_layouts_place_the_card() {
        let strip = chrome_layout(input(EffectiveLayout::TopStrip, 9.0));
        assert_eq!(strip.card, Rect::new(9.0, 42.0, 1494.0, 898.0));
        assert_eq!(strip.lights, Some(lights::TOP_STRIP_CENTER));
        assert!(strip.strip.is_some() && strip.sidebar.is_none());
        let arc = chrome_layout(input(EffectiveLayout::ArcSidebar, 9.0));
        assert_eq!(arc.toolbar, 0.0);
        assert_eq!(arc.lights, Some(lights::ARC_CENTER));
        assert_eq!(arc.card.y, 9.0);
        assert!(arc.first_row_top > arc.header + ARC_FIELD_ROW);
        assert!(arc.sidebar_shows_address());
        assert!(arc.sidebar_field);
    }

    #[test]
    fn a_minimal_arc_sidebar_keeps_the_header_but_drops_the_field_row() {
        let minimal = chrome_layout(LayoutInput {
            field_hidden: true,
            ..input(EffectiveLayout::ArcSidebar, 0.0)
        });
        assert!(minimal.sidebar_shows_address());
        assert!(!minimal.sidebar_field);
        assert_eq!(minimal.toolbar, 0.0);
        assert_eq!(minimal.header, sidebar::HEADER);
        assert_eq!(minimal.first_row_top, sidebar::PINNED_TOP);
        assert_eq!(minimal.card.x, 190.0);
        let docked = chrome_layout(LayoutInput {
            field_hidden: true,
            ..input(EffectiveLayout::Sidebar, 9.0)
        });
        assert!(!docked.sidebar_field);
    }

    #[test]
    fn a_trailing_sidebar_mirrors_the_card() {
        let mut trailing = input(EffectiveLayout::Sidebar, 9.0);
        trailing.trailing = true;
        let layout = chrome_layout(trailing);
        assert_eq!(layout.card.x, 9.0);
        assert_eq!(layout.card.right(), 1512.0 - 190.0);
        assert_eq!(layout.sidebar.map(|s| s.x), Some(1322.0));
        assert_eq!(layout.lights, Some([1322.0 + 25.0, 30.0]));
        trailing.dock = 0.5;
        let sliding = chrome_layout(trailing);
        let sidebar = sliding.sidebar.expect("half docked");
        assert_eq!(sidebar.x, 1322.0 + 95.0);
        assert_eq!(sliding.lights, Some([sidebar.x + 25.0, 30.0]));
    }

    #[test]
    fn a_full_screen_page_fills_the_window_and_hides_the_chrome() {
        for layout in [
            EffectiveLayout::Sidebar,
            EffectiveLayout::ArcSidebar,
            EffectiveLayout::TopStrip,
        ] {
            let mut page = input(layout, 8.0);
            page.page_full_screen = true;
            let out = chrome_layout(page);
            assert_eq!(out.card, Rect::new(0.0, 0.0, 1512.0, 949.0));
            assert_eq!(out.page(), out.card);
            assert_eq!(out.toolbar, 0.0);
            assert_eq!(out.frame.radius, 0.0);
            assert!(out.sidebar.is_none() && out.strip.is_none() && out.resize.is_none());
            assert!(out.lights.is_none());
        }
    }

    #[test]
    fn the_sidebar_still_peeks_over_a_full_screen_page() {
        for trailing in [false, true] {
            let mut page = input(EffectiveLayout::Sidebar, 8.0);
            page.page_full_screen = true;
            page.peek = 1.0;
            page.trailing = trailing;
            let out = chrome_layout(page);
            let peek = out.peek.expect("the sidebar peeks");
            assert_eq!(out.card, Rect::new(0.0, 0.0, 1512.0, 949.0));
            let resize = out
                .resize
                .expect("the floating sidebar keeps its resize edge");
            let edge = if trailing { peek.x } else { peek.right() };
            assert_eq!(resize.x + resize.w / 2.0, edge);
        }
    }

    #[test]
    fn the_floating_sidebar_has_a_resize_edge_only_once_fully_out() {
        for trailing in [false, true] {
            let mut hidden = input(EffectiveLayout::Sidebar, 9.0);
            hidden.dock = 0.0;
            hidden.trailing = trailing;
            for sliding in [0.1, 0.5, 0.99] {
                hidden.peek = sliding;
                let out = chrome_layout(hidden);
                assert!(out.peek.is_some() && out.resize.is_none());
            }
            hidden.peek = 1.0;
            let out = chrome_layout(hidden);
            let peek = out.peek.expect("the sidebar peeks");
            let resize = out.resize.expect("the floating sidebar has a resize edge");
            let edge = if trailing { peek.x } else { peek.right() };
            assert_eq!(resize.x + resize.w / 2.0, edge);
            assert_eq!(resize.y, peek.y + sidebar::HEADER);
            assert_eq!(resize.bottom(), peek.bottom());
        }
    }

    #[test]
    fn full_screen_hides_the_lights() {
        let mut full = input(EffectiveLayout::Sidebar, 9.0);
        full.full_screen = true;
        assert_eq!(chrome_layout(full).lights, None);
    }

    #[test]
    fn little_ardia_sits_below_its_bar() {
        let (card, lights) = little_ardia_layout(900.0, 640.0, 9.0);
        assert_eq!(card, Rect::new(9.0, 38.0, 882.0, 593.0));
        assert_eq!(lights, [20.0, 19.0]);
    }

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
    }

    #[test]
    fn frame_drag_strips_cover_all_four_edges_when_sidebar_is_collapsed() {
        let mut hidden = input(EffectiveLayout::ArcSidebar, 8.0);
        hidden.dock = 0.0;
        let layout = chrome_layout(hidden);
        let strips = frame_drag_rects(&layout, false, false);
        assert_eq!(
            strips,
            vec![
                FrameDragStrip {
                    id: "window-frame-drag-top",
                    rect: Rect::new(0.0, 0.0, 1512.0, 8.0),
                },
                FrameDragStrip {
                    id: "window-frame-drag-bottom",
                    rect: Rect::new(0.0, 941.0, 1512.0, 8.0),
                },
                FrameDragStrip {
                    id: "window-frame-drag-left",
                    rect: Rect::new(0.0, 8.0, 8.0, 933.0),
                },
                FrameDragStrip {
                    id: "window-frame-drag-right",
                    rect: Rect::new(1504.0, 8.0, 8.0, 933.0),
                },
            ]
        );
        for strip in &strips {
            assert!(!rects_overlap(strip.rect, layout.card));
        }
    }

    #[test]
    fn dock_viewport_keeps_trailing_panel_reservations_as_the_window_changes() {
        for trailing in [false, true] {
            for (width, extension_room, plugin_room) in [
                (1512.0, 372.0, 0.0),
                (1512.0, 0.0, 284.0),
                (1240.0, 422.0, 324.0),
                (600.0, 422.0, 324.0),
            ] {
                let mut parameters = input(EffectiveLayout::Sidebar, 9.0);
                parameters.width = width;
                parameters.trailing = trailing;
                let frame = |dock| {
                    let mut layout = chrome_layout(LayoutInput { dock, ..parameters });
                    layout.reserve_side_panel_room(extension_room + plugin_room);
                    layout
                };
                let undocked = frame(0.0).page();
                for dock in [0.0, 0.25, 0.75, 1.0, 0.75, 0.25, 0.0] {
                    let layout = frame(dock);
                    let native = layout.native_page(true);
                    assert_eq!(
                        native.w, undocked.w,
                        "dock {dock}, right {trailing}, window {width}"
                    );
                    if native.w > 0.0 {
                        assert_eq!(native, undocked);
                    }
                    assert_eq!(layout.native_page(false), layout.page());
                    assert!(layout.page().w <= undocked.w);
                }
            }
        }
    }

    #[test]
    fn frame_drag_strips_avoid_sidebar_resize_handle_and_side_panel() {
        for trailing in [false, true] {
            let mut docked = input(EffectiveLayout::Sidebar, 12.0);
            docked.trailing = trailing;
            let mut layout = chrome_layout(docked);
            let side_panel = Rect::new(layout.card.right() - 320.0, 12.0, 320.0, 925.0);
            layout.reserve_side_panel_room(332.0);
            let strips = frame_drag_rects(&layout, false, false);
            assert_eq!(strips.len(), 3);
            for strip in &strips {
                assert!(!rects_overlap(strip.rect, layout.card));
                if let Some(sb) = layout.sidebar {
                    assert!(!rects_overlap(strip.rect, sb));
                }
                if let Some(resize) = layout.resize {
                    assert!(!rects_overlap(strip.rect, resize));
                }
                if !trailing {
                    assert!(!rects_overlap(strip.rect, side_panel));
                }
            }
        }
    }

    #[test]
    fn top_strip_keeps_side_and_bottom_frame_drags_and_omits_top() {
        let layout = chrome_layout(input(EffectiveLayout::TopStrip, 8.0));
        let strips = frame_drag_rects(&layout, false, false);
        assert!(strips.iter().all(|s| s.id != "window-frame-drag-top"));
        assert_eq!(strips.len(), 3);
        for strip in &strips {
            assert!(!rects_overlap(strip.rect, layout.card));
            if let Some(top) = layout.strip {
                assert!(!rects_overlap(strip.rect, top));
            }
        }
    }

    #[test]
    fn frame_drag_strips_disappear_when_borderless_or_full_screen() {
        let zero = chrome_layout(input(EffectiveLayout::ArcSidebar, 0.0));
        assert!(frame_drag_rects(&zero, false, false).is_empty());
        let framed = chrome_layout(input(EffectiveLayout::ArcSidebar, 8.0));
        assert!(frame_drag_rects(&framed, true, false).is_empty());
        assert!(frame_drag_rects(&framed, false, true).is_empty());
    }

    #[test]
    fn little_ardia_frame_drag_strips_surround_the_card_without_overlap() {
        let (card, _) = little_ardia_layout(900.0, 640.0, 8.0);
        let strips = little_ardia_frame_drag_rects(900.0, 640.0, card, false);
        assert_eq!(
            strips,
            vec![
                FrameDragStrip {
                    id: "window-frame-drag-bottom",
                    rect: Rect::new(0.0, 632.0, 900.0, 8.0),
                },
                FrameDragStrip {
                    id: "window-frame-drag-left",
                    rect: Rect::new(0.0, 38.0, 8.0, 594.0),
                },
                FrameDragStrip {
                    id: "window-frame-drag-right",
                    rect: Rect::new(892.0, 38.0, 8.0, 594.0),
                },
            ]
        );
        for strip in &strips {
            assert!(!rects_overlap(strip.rect, card));
        }
        assert!(little_ardia_frame_drag_rects(900.0, 640.0, card, true).is_empty());
    }
}
