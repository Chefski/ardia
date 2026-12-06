pub mod app_menu;
pub mod away_title;
pub mod clean_up_upsell;
pub mod clear_divider;
pub mod completed_footer;
pub mod dock_drag;
pub mod drag;
pub mod drag_motion;
pub mod drag_profiles;
pub mod edge_peek;
pub mod folders;
pub mod footer;
pub mod group_list;
pub mod header;
pub mod header_room;
pub mod hover_card;
pub mod icon_picker;
pub mod list_motion;
pub mod live_folders;
pub mod model;
pub mod motion_clock;
pub mod mouse_buttons;
pub mod overflow_menu;
pub mod pager;
pub mod paint_log;
pub mod peek_backdrop;
pub mod pinned_grid;
pub mod pinned_split;
pub mod resize;
pub mod row_look;
pub mod scroll_edge;
pub mod scroll_hold;
pub mod search_tabs;
pub mod selected_pill;
pub mod sort_tabs;
pub mod split_rules;
pub mod strip_counts;
pub mod strip_drag;
pub mod strip_hover;
pub mod strip_layout;
pub mod strip_modes;
pub mod strip_motion;
pub mod tab_row;
pub mod tab_strip;
pub mod tab_switcher;
pub mod tidy_tabs;
pub mod tile_letters;
pub mod update_button;

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use crate::scale::px;
use ardia_state::ProfileId;
use ardia_state::windows::WindowKind;
use ardia_theme::layout::sidebar;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, MouseButton, ParentElement, Pixels, ScrollDelta, SharedString, Styled, TouchPhase,
    Window, div, prelude::*,
};

use crate::msg::{MenuTarget, Msg};
use crate::primitives::icons::Icon;
use crate::sidebar::footer::{footer, footer_height, footer_moving};
use crate::sidebar::header::header;
use crate::sidebar::pager::{Phase, with_pager};
use crate::sidebar::scroll_edge::{
    EDGE_INSET, edge_line, hidden_below, scrolled_past_top, span_of, toolbar_edge_lift,
};
use crate::window::chrome::Chrome;
use crate::window::layout::{ARC_FIELD_GAP, ARC_FIELD_ROW, Rect};

pub use crate::sidebar::footer::{
    FOOTER_BOTTOM_GAP, SWITCHER_ICON, SWITCHER_ICON_CELL, SwitcherLevels, switcher_band_top,
    switcher_cell, switcher_levels,
};

pub const LIGHTS_RESERVE: f32 = header::INDICATOR_X;
pub const PROFILE_NAME_MIN: f32 = sidebar::PROFILE_NAME_MIN_TRUNCATED;
pub const DOCK_SHARE: f32 = 0.4;
pub const DOCK_SLACK: f32 = 12.0;
pub const DOCKED_ROW_PAD: f32 = 6.0;
pub const DOCKED_LIST_PAD: f32 = 24.0;
pub const TILES_TO_LIST: f32 = 6.0;
pub const DOCKED_TILES_GAP: f32 = 6.0;
pub const FIELD_BORDER: f32 = 0.5;
pub const FIELD_PLACEHOLDER: &str = "Search or enter address";
pub const FIELD_CONTROL_BOX: f32 = 24.0;
pub const FIELD_CONTROL_INSET: f32 = (ARC_FIELD_ROW - FIELD_CONTROL_BOX) / 2.0;
pub const FIELD_TEXT_GAP: f32 = 6.0;
pub const FIELD_TEXT_ALONE: f32 = 10.0;
pub const FIELD_TRAIL_FADE: f32 = 14.0;
const FIELD_EMPTY_LEFT: f32 = 12.0;
const FIELD_ADDRESS_MIN: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldButtons {
    pub leading: bool,
    pub site_controls: bool,
    pub page: bool,
}

pub fn field_buttons(always: bool, hovered: bool, insecure: bool) -> FieldButtons {
    let shown = always || hovered;
    FieldButtons {
        leading: always || insecure,
        site_controls: shown && !always && !insecure,
        page: shown,
    }
}

pub fn grid_height(count: usize, inner_width: f32, balanced: bool) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let (columns, _) = pinned_grid::pin_grid(count, inner_width, balanced);
    let rows = count.div_ceil(columns.max(1)) as f32;
    rows * sidebar::pinned_tile_height() + (rows - 1.0) * sidebar::PINNED_TILE_GAP
}

pub fn tiles_fit_dock(
    count: usize,
    inner_width: f32,
    page_height: f32,
    top_gap: f32,
    balanced: bool,
) -> bool {
    if count == 0 || page_height <= 0.0 {
        return true;
    }
    let room = page_height * DOCK_SHARE - top_gap - EDGE_INSET - sidebar::SCROLL_EDGE_LINE;
    grid_height(count, inner_width, balanced) <= room
}

pub fn docked_after(docked: bool, slack: f32) -> bool {
    if docked {
        slack < 1.0
    } else {
        slack < DOCK_SLACK
    }
}

fn note_dock_change(docked: bool, folding: bool) {
    let consent = ardia_telemetry::consent::consent_now();
    let field = if docked {
        "sidebar_new_tab_docks"
    } else {
        "sidebar_new_tab_undocks"
    };
    ardia_telemetry::counts::add_for(consent.as_ref(), field, 1);
    if folding {
        ardia_telemetry::counts::add_for(consent.as_ref(), "sidebar_new_tab_fold_handoffs", 1);
    }
}

pub fn docked_footer() -> f32 {
    2.0 * DOCKED_ROW_PAD + sidebar::row_height()
}

pub fn dock_at_rest(docked: bool, viewport: f32, rows: f32) -> bool {
    let slack = if docked {
        viewport - DOCKED_LIST_PAD - rows - (sidebar::row_height() + sidebar::row_gap())
    } else {
        viewport - rows
    };
    docked_after(docked, slack.max(0.0))
}

pub fn dock_during(docked: bool, viewport: f32, rows: f32, folding: Option<f32>) -> bool {
    let rest = dock_at_rest(docked, viewport, rows + folding.unwrap_or(0.0));
    if folding.is_none() || rest == docked || docked {
        return rest;
    }
    viewport - rows <= DOCKED_ROW_PAD
}

pub fn visible_slots(position: f32, pages: usize) -> Vec<usize> {
    (0..pages)
        .filter(|slot| (*slot as f32 - position).abs() < 1.0)
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
struct PageSnapKey {
    sections_gen: u64,
    active: Option<ardia_state::TabId>,
    scroll_y: u32,
    width: u32,
    height: u32,
    sidebar_field: bool,
    dark: bool,
    glass: bool,
    balanced_top_apps: bool,
    new_tab_at_top: bool,
    pinned_shown: bool,
    new_tab_shown: bool,
    first_row_top: u32,
    header: u32,
    card_y: u32,
    toolbar: u32,
    folding: Option<u32>,
    docked: bool,
    top_apps_anchored: bool,
    recording_log: bool,
    text_bits: [u32; 4],
    accent_bits: [u32; 4],
}

struct CachedPageSnapshot {
    key: PageSnapKey,
    scale: u32,
    epoch: (u64, u64),
    snapshot: std::rc::Rc<gpui::SceneSnapshot>,
    scroll_bounds: Bounds<Pixels>,
    scroll_child_bounds: std::rc::Rc<Vec<Bounds<Pixels>>>,
    debug_bounds: std::rc::Rc<Vec<(String, Bounds<Pixels>)>>,
    painted_log: std::rc::Rc<Vec<paint_log::Painted>>,
}

thread_local! {
    static DOCKED: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    static LIST_OFFSETS: RefCell<HashMap<String, (f32, Instant)>> = RefCell::new(HashMap::new());
    static LIST_CADENCE: RefCell<ScrollCadence> = RefCell::new(ScrollCadence::default());
    static PAGE_SNAPSHOTS: RefCell<HashMap<String, CachedPageSnapshot>> = RefCell::new(HashMap::new());
}

const NEW_SCROLL_GAP_MS: f32 = 250.0;
const STALL_GAP_MS: f32 = 34.0;
const FRAME_PACED_GAP_MS: f32 = 24.0;
const STEADY_PT_PER_MS: f32 = 0.2;

#[derive(Debug, Default)]
pub struct ScrollCadence {
    last: Option<(Instant, f32, String)>,
    steady: bool,
}

impl ScrollCadence {
    pub fn scrolled(&mut self, at: Instant, y: f32, list: &str) -> Option<&'static str> {
        let (gap, moved, same_list) = match &self.last {
            Some((when, seen, seen_list)) => (
                at.saturating_duration_since(*when).as_secs_f32() * 1000.0,
                (y - seen).abs(),
                seen_list == list,
            ),
            None => (f32::INFINITY, 0.0, false),
        };
        let was_steady = same_list && self.steady;
        self.steady =
            same_list && gap > 0.0 && gap <= FRAME_PACED_GAP_MS && moved / gap >= STEADY_PT_PER_MS;
        self.last = Some((at, y, list.to_owned()));
        if gap > NEW_SCROLL_GAP_MS {
            Some("sidebar_scrolls")
        } else if gap > STALL_GAP_MS && was_steady {
            Some("sidebar_scroll_stalls")
        } else {
            None
        }
    }
}

pub(crate) fn forget_window(window: &str) {
    scroll_hold::forget_window(window);
    DOCKED.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
    LIST_OFFSETS.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
    PAGE_SNAPSHOTS.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    let mut kept = scroll_hold::kept_for(window);
    kept.extend([
        (
            "sidebar::DOCKED",
            DOCKED.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
        (
            "sidebar::LIST_OFFSETS",
            LIST_OFFSETS.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
        (
            "sidebar::PAGE_SNAPSHOTS",
            PAGE_SNAPSHOTS.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
    ]);
    kept
}

pub const SCROLL_SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

fn list_scrolling(window: &str, key: &str, offset: f32, now: Instant) -> bool {
    LIST_OFFSETS.with(|offsets| {
        let mut offsets = offsets.borrow_mut();
        match offsets.get_mut(key) {
            Some((seen, moved)) => {
                if (*seen - offset).abs() > f32::EPSILON {
                    *seen = offset;
                    *moved = now;
                    scroll_hold::note_scrolled(window, now);
                    if let Some(field) =
                        LIST_CADENCE.with(|c| c.borrow_mut().scrolled(now, offset, key))
                    {
                        ardia_telemetry::counts::count(field);
                    }
                }
                now.duration_since(*moved) < SCROLL_SETTLE
            }
            None => {
                offsets.insert(
                    key.to_owned(),
                    (offset, now.checked_sub(SCROLL_SETTLE).unwrap_or(now)),
                );
                false
            }
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Frames {
    Still,
    Ambient,
    Interactive,
}

impl Frames {
    pub(crate) fn for_motion(interactive: bool, ambient: bool) -> Self {
        if interactive {
            Frames::Interactive
        } else if ambient {
            Frames::Ambient
        } else {
            Frames::Still
        }
    }
}

impl Element for Frames {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = gpui::Style {
            position: gpui::Position::Absolute,
            ..gpui::Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        match self {
            Frames::Interactive => window.request_interactive_frame(),
            Frames::Ambient => window.request_animation_frame(),
            Frames::Still => {}
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

pub fn sidebar_address_field(c: &Chrome) -> AnyElement {
    address_field(c)
}

fn address_field(c: &Chrome) -> AnyElement {
    let p = *c.p;
    let empty = c.active.is_none_or(|tab| tab.url.is_empty());
    let field_hovered = crate::window::hover_hold::address_field_hovered(c);
    div()
        .id("arc-address")
        .debug_selector(|| "arc-address".into())
        .on_scroll(crate::window::page_overlays::tab_swipe_handler(
            c.emit,
            c.state.settings.swipe_between_tabs,
            crate::window::page_overlays::SwipeSurface::SidebarField,
        ))
        .flex_none()
        .h(px(ARC_FIELD_ROW))
        .mb(px(ARC_FIELD_GAP))
        .relative()
        .rounded(px(row_look::chrome_radius()))
        .child(crate::window::hover_hold::sidebar_field_probe(
            c.window.id.as_str().to_owned(),
        ))
        .map(|this| {
            if c.look.glass {
                let states = if field_hovered {
                    crate::primitives::glass_states::GlassStates::held(
                        crate::primitives::glass::GlassState::Lit,
                    )
                } else {
                    crate::primitives::glass_states::GlassStates::HOVER_ONLY
                };
                this.group(crate::primitives::glass_states::GLASS_CONTROL_GROUP)
                    .child(crate::primitives::glass_states::stateful_glass(
                        c.look,
                        row_look::chrome_radius(),
                        states,
                        crate::primitives::glass_states::GlassBacking::Native,
                    ))
            } else {
                this.bg(if field_hovered {
                    p.tab_hover
                } else {
                    p.pinned_resting
                })
                .border(px(FIELD_BORDER))
                .border_color(p.pinned_resting_stroke)
                .hover(move |style| style.bg(p.tab_hover))
            }
        })
        .when_some(c.active.filter(|_| !empty), |this, tab| {
            this.child(field_load(c, tab))
        })
        .flex()
        .items_center()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(c.emit.click(Msg::OpenCommandPanel {
            new_tab: false,
            text: None,
        }))
        .map(|this| {
            let show_incognito = crate::content::toolbar::incognito_cue_placement(c)
                == crate::content::toolbar::IncognitoCuePlacement::SidebarAddressField;
            let this = this.when(show_incognito, |this| {
                use crate::primitives::a11y::Accessible;
                this.child(
                    div()
                        .id("arc-address-incognito")
                        .a11y(crate::primitives::a11y::Role::Group, "Incognito")
                        .debug_selector(|| "arc-address-incognito".into())
                        .flex_none()
                        .ml(px(FIELD_CONTROL_INSET + 2.0))
                        .w(px(16.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(crate::primitives::controls::tooltip(
                            "Incognito".into(),
                            c.p,
                        ))
                        .child(crate::primitives::icons::icon(
                            Icon::Incognito,
                            12.,
                            p.text_secondary,
                        )),
                )
            });
            if empty {
                this.when(!show_incognito, |this| this.pl(px(FIELD_EMPTY_LEFT)))
                    .on_hover({
                        let emit = c.emit.clone();
                        move |hovered, window, cx| emit.send(Msg::UrlHover(*hovered), window, cx)
                    })
                    .child(
                        div()
                            .when_else(
                                show_incognito,
                                |this| this.pl(px(FIELD_TEXT_GAP)),
                                |this| this.ml(px(-2.0)),
                            )
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(crate::primitives::tokens::type_size::body()))
                            .text_color(p.placeholder)
                            .child(SharedString::new_static(FIELD_PLACEHOLDER)),
                    )
                    .children(
                        field_accessories(
                            c,
                            field_hovered,
                            None,
                            Some("empty_tab_sidebar_extension_presses"),
                        )
                        .map(|row| {
                            div()
                                .flex_none()
                                .pr(px(ardia_theme::tokens::space::XS))
                                .child(row)
                        }),
                    )
            } else {
                this.pr(px(FIELD_CONTROL_INSET))
                    .on_hover({
                        let emit = c.emit.clone();
                        move |hovered, window, cx| emit.send(Msg::UrlHover(*hovered), window, cx)
                    })
                    .on_mouse_down(MouseButton::Right, {
                        let emit = c.emit.clone();
                        let tab = c.active.map(|t| t.id.clone());
                        move |event, window, cx| {
                            cx.stop_propagation();
                            if let Some(tab) = tab.clone() {
                                emit.send(
                                    Msg::Menu(Some((
                                        MenuTarget::UrlBar(tab, None),
                                        event.position,
                                    ))),
                                    window,
                                    cx,
                                );
                            }
                        }
                    })
                    .children(field_page(c, show_incognito))
            }
        })
        .children(drag::pin_field_zone(c))
        .into_any_element()
}

pub fn field_load_width(sidebar_width: f32) -> f32 {
    (sidebar_width - 2.0 * sidebar::INSET).max(0.0)
}

fn field_accessories(
    c: &Chrome,
    hovered: bool,
    buttons: Option<FieldButtons>,
    pressed: Option<&'static str>,
) -> Option<AnyElement> {
    let shown = crate::content::toolbar::sidebar_field_extensions_shown(c, hovered);
    let room = field_accessory_room(c.layout.sidebar_width, buttons);
    let (plugins, extensions) =
        crate::content::toolbar::sidebar_field_accessories(c, shown, room, pressed);
    if plugins.is_none() && extensions.is_none() {
        return None;
    }
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(ardia_theme::layout::toolbar::ITEM_GAP))
            .children(plugins)
            .children(extensions)
            .into_any_element(),
    )
}

pub(crate) fn field_accessory_room(sidebar_width: f32, buttons: Option<FieldButtons>) -> f32 {
    let chrome = match buttons {
        None => FIELD_EMPTY_LEFT + ardia_theme::tokens::space::XS,
        Some(buttons) => {
            let text = if buttons.leading {
                FIELD_CONTROL_INSET + FIELD_TEXT_GAP
            } else {
                FIELD_TEXT_ALONE
            };
            let controls = [buttons.leading, buttons.page, buttons.site_controls]
                .into_iter()
                .filter(|shown| *shown)
                .count();
            FIELD_CONTROL_INSET + text + controls as f32 * FIELD_CONTROL_BOX
        }
    };
    (field_load_width(sidebar_width) - 2.0 * FIELD_BORDER - chrome - FIELD_ADDRESS_MIN).max(0.0)
}

fn field_load(c: &Chrome, tab: &ardia_state::tabs::Tab) -> AnyElement {
    let border = if c.look.glass { 0.0 } else { FIELD_BORDER };
    let width = field_load_width(c.layout.sidebar_width);
    div()
        .debug_selector(|| "sidebar-field-load".into())
        .absolute()
        .top(px(-border))
        .left(px(-border))
        .w(px(width))
        .h(px(ARC_FIELD_ROW))
        .child(crate::content::load_fill::FieldLoadFill {
            id: ElementId::Name(SharedString::from(format!("sidebar-field-load:{}", tab.id))),
            loading: tab.live.loading,
            progress: tab.live.progress,
            width,
            height: ARC_FIELD_ROW,
            color: crate::content::toolbar::field_load_color(c),
            radius: row_look::chrome_radius(),
        })
        .into_any_element()
}

fn field_control(
    c: &Chrome,
    id: &'static str,
    glyph: Icon,
    active: bool,
    tip: SharedString,
    msg: Msg,
) -> AnyElement {
    let p = c.p;
    crate::primitives::controls::IconButton::new(id, glyph, p)
        .selector(id)
        .square(
            FIELD_CONTROL_BOX,
            row_look::concentric(row_look::chrome_radius(), FIELD_CONTROL_INSET),
        )
        .glyph(13.0)
        .toggled(active.then_some(p.toolbar_pressed))
        .tooltip(tip, p)
        .on_click({
            let emit = c.emit.clone();
            let opens_site = !active
                && matches!(
                    msg,
                    Msg::TogglePopover(ardia_state::windows::Popover::SiteControls)
                );
            move |_, window, cx| {
                if opens_site {
                    ardia_telemetry::counts::count("site_controls_opens_from_sidebar_field");
                }
                emit.send(msg.clone(), window, cx);
            }
        })
        .into_any_element()
}

fn field_page(c: &Chrome, show_incognito: bool) -> Vec<AnyElement> {
    let Some(tab) = c.active else {
        return Vec::new();
    };
    let p = *c.p;
    let site_open = matches!(
        c.window.chrome.popover,
        Some(ardia_state::windows::Popover::SiteControls)
    );
    let hovered = crate::window::hover_hold::address_field_hovered(c);
    let insecure = matches!(
        tab.live.security,
        ardia_state::tabs::SecurityState::Insecure | ardia_state::tabs::SecurityState::Dangerous
    );
    let always =
        c.state.settings.address_bar_buttons == ardia_state::settings::AddressBarButtons::Always;
    let shown = field_buttons(always, hovered, insecure);
    let host = crate::content::toolbar::page_host_label(&tab.url);
    let trail = crate::content::toolbar::url_trail(
        &tab.url,
        &tab.display_title(),
        hovered,
        c.state.settings.show_full_url,
    );
    let site = Msg::TogglePopover(ardia_state::windows::Popover::SiteControls);
    let mut out = Vec::new();
    if shown.leading {
        out.push(
            div()
                .ml(px(FIELD_CONTROL_INSET))
                .child(field_control(
                    c,
                    "field-site",
                    if insecure {
                        Icon::LockWarning
                    } else {
                        Icon::Sliders
                    },
                    site_open,
                    SharedString::new_static(if insecure {
                        "Connection is not secure"
                    } else {
                        "Site Controls"
                    }),
                    site.clone(),
                ))
                .into_any_element(),
        );
    }
    out.push(
        div()
            .flex_1()
            .min_w_0()
            .pl(px(if shown.leading || show_incognito {
                FIELD_TEXT_GAP
            } else {
                FIELD_TEXT_ALONE
            }))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .truncate()
                    .text_size(px(crate::primitives::tokens::type_size::body()))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(SharedString::from(host)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml(px(-2.0))
                    .h(px(18.0))
                    .flex()
                    .when(!trail.is_empty(), |this| {
                        this.debug_selector(|| "url-trail-shown".into())
                    })
                    .child(
                        crate::primitives::fade_label::fade_label(trail, p.text_secondary, 13.0)
                            .fade_width(FIELD_TRAIL_FADE),
                    ),
            )
            .into_any_element(),
    );
    if shown.page {
        let bookmarks = c.state.settings.show_bookmarks;
        let bookmarked = bookmarks
            && c.state
                .bookmarks_of(&tab.profile_id)
                .is_some_and(|tree| tree.find_url(&tab.url).is_some());
        out.push(if bookmarks {
            field_control(
                c,
                "field-bookmark",
                if bookmarked {
                    Icon::BookmarkFill
                } else {
                    Icon::Bookmark
                },
                false,
                if bookmarked {
                    SharedString::new_static("Remove Bookmark")
                } else {
                    crate::content::find_bar::with_shortcut(
                        "Bookmark This Page",
                        crate::keybindings::hint(c.state, "bookmarkPage"),
                    )
                },
                Msg::command("bookmarkPage"),
            )
        } else {
            field_control(
                c,
                "field-copy",
                Icon::Link,
                false,
                crate::content::find_bar::with_shortcut(
                    "Copy URL",
                    crate::keybindings::hint(c.state, "copyUrl"),
                ),
                Msg::command("copyUrl"),
            )
        });
    }
    if shown.site_controls {
        out.push(field_control(
            c,
            "field-site-trailing",
            Icon::Sliders,
            site_open,
            SharedString::new_static("Site Controls"),
            site,
        ));
    }
    if let Some(row) = field_accessories(c, hovered, Some(shown), None) {
        out.push(row);
    }
    out
}

fn rows(
    c: &Chrome,
    sections: &model::Sections,
    profile: &ProfileId,
    inline_new_tab: bool,
    tiles_above: Option<bool>,
    list: (&str, &gpui::ScrollHandle),
    viewport_hint: f32,
) -> AnyElement {
    let clearable = sections.unpinned.len();
    let new_tab_shown = new_tab_shown();
    let new_tab_at_top = new_tab_at_top(c);
    let (pinned, pinned_end_inside) =
        live_folders::pinned_list(c, profile, &sections.pinned, list, viewport_hint)
            .map_or((None, false), |(list, inside)| (Some(list), inside));
    let pinned_rows = pinned.is_some();
    let show_divider = pinned_rows
        || !sections.pinned.is_empty()
        || live_folders::has_folders(profile)
        || (c.state.settings.show_clear_button && clearable > 0)
        || clear_divider::offers_tidy(c);
    div()
        .flex()
        .flex_col()
        .relative()
        .child(list_motion::origin_probe(
            c.window.id.as_str(),
            c.window.profile_id.as_str(),
        ))
        .when(pinned_rows, |this| {
            this.child(
                div()
                    .when(tiles_above == Some(false), |this| {
                        this.mt(px(TILES_TO_LIST))
                    })
                    .flex()
                    .flex_col()
                    .children(pinned),
            )
        })
        .when(!pinned_end_inside, |this| this.child(drag::pinned_tail(c)))
        .when(show_divider, |this| {
            let lift = tiles_above == Some(true) && !pinned_rows;
            this.child(
                div()
                    .when(lift, |this| this.mt(px(-DOCKED_TILES_GAP)))
                    .child(clear_divider::clear_divider(c, profile, clearable)),
            )
        })
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(sidebar::row_gap()))
                .child(list_motion::section_edge_probe(
                    c.window.id.as_str(),
                    c.window.profile_id.as_str(),
                    list_motion::SectionEdge::ListTop,
                ))
                .when(inline_new_tab && new_tab_shown && new_tab_at_top, |this| {
                    this.child(tab_row::new_tab_row(c, false))
                })
                .when(!sections.unpinned.is_empty(), |this| {
                    this.child(unpinned_rows(c, &sections.unpinned, list, viewport_hint))
                })
                .when(inline_new_tab && new_tab_shown && !new_tab_at_top, |this| {
                    this.child(tab_row::sliding_new_tab_row(c))
                }),
        )
        .children(
            (new_tab_at_top || !new_tab_shown)
                .then(|| tab_row::list_end_gap(c))
                .flatten(),
        )
        .children(
            crate::plugins::overlays::mounted_sidebar(&c.window.id)
                .filter(|_| !c.window.profile_id.is_incognito()),
        )
        .into_any_element()
}

pub(crate) fn entry_key(entry: &model::Entry) -> SharedString {
    match entry {
        model::Entry::Tab { tab, .. } => SharedString::from(tab.id.as_str().to_owned()),
        model::Entry::Split { split, .. } => SharedString::from(format!("split:{}", split.id)),
        model::Entry::Group { group, .. } => SharedString::from(format!("group:{}", group.id)),
    }
}

pub(crate) fn active_entry_key(c: &Chrome) -> Option<SharedString> {
    c.active.map(|tab| entry_key_of(c, tab.id.as_str()))
}

fn outer_group_key(c: &Chrome, inner: &str) -> SharedString {
    let outer = ardia_state::groups::ancestors(&c.state.groups, inner)
        .pop()
        .map_or_else(|| inner.to_owned(), |g| g.as_str().to_owned());
    SharedString::from(format!("group:{outer}"))
}

pub(crate) fn entry_key_of(c: &Chrome, tab: &str) -> SharedString {
    let inner = ardia_state::groups::innermost_group_of(&c.state.groups, tab);
    let split = c.state.split_of(tab).filter(|_| {
        ardia_state::tidy::split_row_panes(c.state, &ardia_state::TabId::from(tab))
            .iter()
            .any(|pane| pane.as_str() == tab)
    });
    match (inner, split) {
        (Some(inner), _) => outer_group_key(c, inner.as_str()),
        (None, Some(split)) => SharedString::from(format!("split:{}", split.id)),
        (None, None) => SharedString::from(tab.to_owned()),
    }
}

#[derive(Default)]
pub(crate) struct MotionRows {
    pub(crate) tabs: Vec<ardia_state::TabId>,
    pub(crate) groups: Vec<ardia_state::GroupId>,
    pub(crate) keys: Vec<SharedString>,
}

impl MotionRows {
    pub(crate) fn holds(&self, entry: &model::Entry) -> bool {
        self.tabs.iter().any(|tab| model::entry_holds(entry, tab))
            || matches!(entry, model::Entry::Group { group, .. } if self.groups.contains(&group.id))
    }
}

pub(crate) fn motion_rows(c: &Chrome) -> MotionRows {
    let mut out = MotionRows::default();
    for row in drag_motion::rows_in_motion(c.window.id.as_str()) {
        if let Some(split) = drag::split_row_id(&row) {
            let panes = c
                .state
                .split(split)
                .map(|s| s.tab_ids())
                .unwrap_or_default();
            out.keys
                .extend(panes.first().map(|lead| entry_key_of(c, lead.as_str())));
            out.tabs.extend(panes);
        } else if let Some(group) = row.as_str().strip_prefix("~group:") {
            out.keys.push(outer_group_key(c, group));
            out.groups.push(ardia_state::GroupId::from(group));
        } else {
            out.keys.push(entry_key_of(c, row.as_str()));
            out.tabs.push(row);
        }
    }
    out
}

fn unpinned_rows(
    c: &Chrome,
    entries: &[model::Entry],
    (key, handle): (&str, &gpui::ScrollHandle),
    viewport_hint: f32,
) -> AnyElement {
    let window = c.window.id.as_str();
    let everything = drag::needs_every_row(window);
    let moving = motion_rows(c);
    let revision = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        c.sections.generation.hash(&mut hasher);
        sidebar::row_height().to_bits().hash(&mut hasher);
        sidebar::row_gap().to_bits().hash(&mut hasher);
        hasher.finish()
    };
    crate::primitives::virtual_list::virtual_list(
        SharedString::from(format!("sidebar-rows:{key}")),
        handle,
    )
    .items_with(revision, entries.len(), |ix| {
        crate::primitives::virtual_list::VirtualItem::new(
            entry_key(&entries[ix]),
            model::entry_height(c.state, window, &entries[ix]),
        )
    })
    .gap(sidebar::row_gap())
    .keep(active_entry_key(c))
    .keep(moving.keys)
    .viewport_hint(viewport_hint)
    .render_all(everything)
    .scope(SharedString::from(window.to_owned()))
    .render(|ix, _| group_list::entry(c, &entries[ix]))
}

fn empty_area(c: &Chrome, key: &str, docked: bool) -> AnyElement {
    let emit = c.emit.clone();
    let menu = c.emit.clone();
    div()
        .id(SharedString::from(format!("sidebar-empty:{key}")))
        .debug_selector(|| "sidebar-empty".into())
        .flex_1()
        .min_h(px(if docked { 0.0 } else { 24.0 }))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if event.click_count == 2 {
                emit.send(Msg::command("newTab"), window, cx);
            } else {
                crate::sidebar::header::move_window_natively(window);
            }
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            menu.send(
                Msg::Menu(Some((MenuTarget::NewTab, event.position))),
                window,
                cx,
            )
        })
        .into_any_element()
}

pub fn pinned_shown() -> bool {
    !ardia_theme::theme_look::hides("pinned")
}

pub fn new_tab_shown() -> bool {
    !ardia_theme::theme_look::hides("newTab")
}

pub fn new_tab_at_top(c: &Chrome) -> bool {
    ardia_theme::theme_look::new_tab_at_top().unwrap_or(
        c.state.settings.new_tab_button_position == ardia_state::settings::Placement::Top,
    )
}

pub const GLOW_ROOM: f32 = 24.0;

pub fn list_glow_room(scrolled: bool, lift: f32, under_fixed_tiles: bool) -> f32 {
    let room = if scrolled { lift.max(0.0) } else { GLOW_ROOM };
    if under_fixed_tiles {
        room.min(TILES_TO_LIST)
    } else {
        room
    }
}

pub fn list_side_room(paging: bool) -> f32 {
    if paging { GLOW_ROOM } else { 0.0 }
}

fn edge_slot(line: Option<AnyElement>, top: f32) -> AnyElement {
    div()
        .flex_none()
        .h_0()
        .relative()
        .children(line.map(|line| {
            div()
                .absolute()
                .left(px(-sidebar::INSET))
                .right(px(-sidebar::INSET))
                .top(px(top))
                .child(line)
        }))
        .into_any_element()
}

fn sidebar_top_gap(c: &Chrome) -> f32 {
    if c.layout.sidebar_field {
        0.0
    } else {
        (c.layout.first_row_top - c.layout.header).max(0.0)
    }
}

fn sidebar_inner_width(c: &Chrome) -> f32 {
    (c.layout.sidebar_width - 2.0 * sidebar::INSET).max(0.0)
}

fn top_apps_fit(c: &Chrome, cells: usize, page_height: f32) -> bool {
    cells != 0
        && tiles_fit_dock(
            cells,
            sidebar_inner_width(c),
            page_height,
            sidebar_top_gap(c),
            c.state.settings.balanced_top_apps,
        )
}

fn docked_for(key: &str) -> bool {
    DOCKED.with(|d| d.borrow().get(key).copied().unwrap_or(false))
}

fn page(
    c: &Chrome,
    profile: &ProfileId,
    page_height: f32,
    top_apps_anchored: bool,
    position: f32,
) -> AnyElement {
    let sections = c.sections;
    let key = format!("{}:{profile}", c.window.id);
    let handle = scroll_edge::handle(&key);
    let span = span_of(&handle);
    let arc = c.layout.sidebar_field;
    let inner = sidebar_inner_width(c);
    let top_gap = sidebar_top_gap(c);
    let was_docked = docked_for(&key);
    let player_height = crate::media::sidebar_player::player_height(c, profile, was_docked);
    let has_tiles = pinned_shown() && !sections.tiles.is_empty();
    let cells = folders::cell_count(&sections.tiles);
    let fixed = has_tiles && top_apps_fit(c, cells, page_height - player_height);
    let lift = if (has_tiles && fixed) || arc {
        0.0
    } else {
        toolbar_edge_lift(c.layout.header, c.layout.card.y, c.layout.toolbar)
    };
    let glow_room = list_glow_room(scrolled_past_top(span.offset), lift, has_tiles && fixed);
    let side_room = list_side_room(paging_index(c).is_some());
    let scrolling = list_scrolling(
        c.window.id.as_str(),
        &key,
        span.offset,
        crate::sidebar::motion_clock::now(),
    );
    if scrolling {
        crate::window::parts::note_building_activity();
    }
    let rows_height = handle
        .bounds_for_item(0)
        .map(|b| crate::scale::points(b.size.height));
    let folding = crate::sidebar::group_list::fold_deficit(c.state, c.window.id.as_str(), profile);
    let docked = !new_tab_at_top(c)
        && new_tab_shown()
        && match rows_height {
            Some(height) if span.viewport > 0.0 => {
                dock_during(was_docked, span.viewport - glow_room, height, folding)
            }
            _ => was_docked,
        };
    if docked != was_docked {
        DOCKED.with(|d| d.borrow_mut().insert(key.clone(), docked));
        if *profile == c.window.profile_id {
            note_dock_change(docked, folding.is_some());
        }
    }
    let player_height = if docked == was_docked {
        player_height
    } else {
        crate::media::sidebar_player::player_height(c, profile, docked)
    };
    let floor = (folding.is_some() && !docked).then(|| {
        let bottom = handle.bounds().bottom()
            + if was_docked {
                crate::scale::px(docked_footer())
            } else {
                gpui::Pixels::ZERO
            };
        bottom - crate::scale::px(DOCKED_ROW_PAD + sidebar::row_height())
    });
    tab_row::set_new_tab_floor(&key, floor);
    let top_line = edge_line(c, format!("edge-top:{key}"), scrolled_past_top(span.offset));
    let bottom_line = edge_line(
        c,
        format!("edge-bottom:{key}"),
        hidden_below(span.offset, span.viewport, span.content),
    );
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().flex_none().h(px(top_gap.max(0.0))))
        .when(fixed, |this| {
            let grid = if top_apps_anchored {
                div()
                    .flex_none()
                    .h(px(grid_height(
                        cells,
                        inner,
                        c.state.settings.balanced_top_apps,
                    )))
                    .into_any_element()
            } else {
                tile_grid(c, profile, inner, TILES_TO_LIST)
            };
            this.child(grid)
                .child(div().flex_none().h(px(TILES_TO_LIST)))
        })
        .child(edge_slot(
            top_line,
            -(EDGE_INSET + sidebar::SCROLL_EDGE_LINE) - lift,
        ))
        .child(
            div()
                .id(SharedString::from(format!("sidebar-list:{key}")))
                .debug_selector(|| "sidebar-list".into())
                .flex_1()
                .min_h_0()
                .mx(px(-sidebar::INSET - side_room))
                .px(px(sidebar::INSET + side_room))
                .mt(px(-glow_room))
                .pt(px(glow_room))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&handle)
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .children(drag::pin_slot_gap(c))
                        .when(has_tiles && !fixed, |this| {
                            this.child(crate::window::parts::inline_while(scrolling, || {
                                tile_grid(c, profile, inner, 0.0)
                            }))
                        })
                        .child(crate::window::parts::inline_while(scrolling, || {
                            rows(
                                c,
                                sections,
                                profile,
                                !docked,
                                has_tiles.then_some(fixed),
                                (&key, &handle),
                                (page_height - player_height).max(0.0),
                            )
                        }))
                        .children(
                            (*profile == c.window.profile_id)
                                .then(|| clean_up_upsell::upsell(c))
                                .flatten(),
                        ),
                )
                .child(empty_area(c, &key, docked))
                .when(docked, |this| {
                    this.child(div().flex_none().h(px(DOCKED_LIST_PAD)))
                }),
        )
        .child(edge_slot(bottom_line, -sidebar::SCROLL_EDGE_LINE))
        .children(crate::media::sidebar_player::sidebar_player(
            c, profile, docked, position,
        ))
        .when(docked, |this| {
            this.child(
                div()
                    .flex_none()
                    .py(px(DOCKED_ROW_PAD))
                    .child(tab_row::new_tab_row(c, true)),
            )
        })
        .into_any_element()
}

fn tile_grid(c: &Chrome, profile: &ProfileId, inner: f32, floor: f32) -> AnyElement {
    let profile = profile.clone();
    let group = crate::primitives::glass::pinned_grid_glass_group(profile.as_str());
    let deps = ((u64::from(inner.to_bits()) << 32) | u64::from(floor.to_bits()))
        ^ group
        ^ pinned_grid::DeviceScale::of(c).bits().rotate_left(16);
    crate::window::parts::sidebar_part(
        c,
        "pinned-grid",
        deps,
        tab_row::list_in_motion(c),
        move |c| pinned_grid::pinned_grid(c, &profile, &c.sections.tiles, inner, floor),
    )
}

pub(crate) fn page_active<'a>(
    c: &Chrome<'a>,
    profile: &ProfileId,
) -> Option<&'a std::sync::Arc<ardia_state::tabs::Tab>> {
    let window = c.window;
    let state = c.state;
    window
        .active_tab_ids
        .get(profile)
        .and_then(|id| state.tab(id.as_str()))
        .filter(|tab| tab.window_id == window.id)
}

fn paging_index(c: &Chrome) -> Option<usize> {
    if c.window.kind == WindowKind::Incognito {
        return None;
    }
    c.state
        .profile_order
        .iter()
        .position(|id| *id == c.window.profile_id)
}

fn color_bits(color: gpui::Hsla) -> [u32; 4] {
    [
        color.h.to_bits(),
        color.s.to_bits(),
        color.l.to_bits(),
        color.a.to_bits(),
    ]
}

fn motion_busy(window_key: &str) -> bool {
    list_motion::in_motion(window_key)
        || crate::sidebar::drag_motion::busy(window_key)
        || crate::sidebar::dock_drag::active(window_key)
        || crate::sidebar::dock_drag::moving(window_key, crate::sidebar::motion_clock::now())
}

const SLIDE_CAPTURE_MARGIN: f32 = 16_384.0;

fn slide_capture_mask(size: gpui::Size<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: gpui::point(px(-SLIDE_CAPTURE_MARGIN), px(-SLIDE_CAPTURE_MARGIN)),
        size: gpui::size(
            size.width + px(SLIDE_CAPTURE_MARGIN * 2.0),
            size.height + px(SLIDE_CAPTURE_MARGIN * 2.0),
        ),
    }
}

type CachedPageHandle = (
    u32,
    (u64, u64),
    std::rc::Rc<gpui::SceneSnapshot>,
    Bounds<Pixels>,
    std::rc::Rc<Vec<Bounds<Pixels>>>,
    std::rc::Rc<Vec<(String, Bounds<Pixels>)>>,
    std::rc::Rc<Vec<paint_log::Painted>>,
);

enum SlidingPrepaint {
    Cached,
    Live(AnyElement),
    Capture(
        AnyElement,
        Bounds<Pixels>,
        Vec<Bounds<Pixels>>,
        Vec<(String, Bounds<Pixels>)>,
        bool,
    ),
}

struct CachedSlidingPage {
    slot_key: String,
    snap_key: PageSnapKey,
    cached: Option<CachedPageHandle>,
    element: Option<AnyElement>,
}

impl Element for CachedSlidingPage {
    type RequestLayoutState = ();
    type PrepaintState = Option<SlidingPrepaint>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.size.height = gpui::relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let scale = window.scale_factor().to_bits();
        let epoch = window.scene_snapshot_epoch();
        let a11y_active = window.is_a11y_active();
        if let Some((
            cached_scale,
            cached_epoch,
            _,
            scroll_bounds,
            scroll_child_bounds,
            debug_bounds,
            _,
        )) = &self.cached
        {
            if !a11y_active && *cached_scale == scale && *cached_epoch == epoch {
                scroll_edge::handle(&self.slot_key).set_bounds_translated(
                    *scroll_bounds,
                    scroll_child_bounds,
                    bounds.origin,
                );
                window.replay_debug_bounds_translated(debug_bounds, bounds.origin);
                return Some(SlidingPrepaint::Cached);
            }
            self.cached = None;
            PAGE_SNAPSHOTS.with(|m| {
                m.borrow_mut().remove(&self.slot_key);
            });
            window.request_animation_frame();
            return None;
        }
        let mut element = self.element.take()?;
        let available = gpui::size(
            gpui::AvailableSpace::Definite(bounds.size.width),
            gpui::AvailableSpace::Definite(bounds.size.height),
        );
        element.layout_as_root(available, window, cx);
        if a11y_active {
            element.prepaint_at(bounds.origin, window, cx);
            return Some(SlidingPrepaint::Live(element));
        }
        let capture_mask = slide_capture_mask(bounds.size);
        let window_key = self.slot_key.split(':').next().unwrap_or("");
        let settle_before = crate::primitives::virtual_list::settle_generation();
        let assets_before = window.pending_asset_loads();
        let ((_, dropped_deferred), debug_bounds) = window.capture_debug_bounds(|window| {
            window.prepaint_inert_for_snapshot(capture_mask, |window| {
                element.prepaint_at(gpui::point(px(0.0), px(0.0)), window, cx);
            })
        });
        let cacheable = !dropped_deferred
            && crate::primitives::virtual_list::settle_generation() == settle_before
            && window.pending_asset_loads() == assets_before
            && !motion_busy(window_key);
        let handle = scroll_edge::handle(&self.slot_key);
        let (scroll_bounds, scroll_child_bounds) = handle.bounds_snapshot();
        handle.set_bounds_translated(scroll_bounds, &scroll_child_bounds, bounds.origin);
        window.replay_debug_bounds_translated(&debug_bounds, bounds.origin);
        Some(SlidingPrepaint::Capture(
            element,
            scroll_bounds,
            scroll_child_bounds,
            debug_bounds,
            cacheable,
        ))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let clip = window.content_mask().bounds;
        match prepaint.take() {
            Some(SlidingPrepaint::Live(mut element)) => {
                element.paint(window, cx);
            }
            Some(SlidingPrepaint::Capture(
                mut element,
                scroll_bounds,
                scroll_child_bounds,
                mut debug_bounds,
                cacheable,
            )) => {
                let capture_mask = slide_capture_mask(bounds.size);
                let window_key = self.slot_key.split(':').next().unwrap_or("");
                let assets_before = window.pending_asset_loads();
                let ((snapshot, paint_debug_bounds), painted_log) = paint_log::capture(|| {
                    window.capture_debug_bounds(|window| {
                        window.capture_scene_snapshot(capture_mask, |window| {
                            element.paint(window, cx);
                        })
                    })
                });
                if !paint_debug_bounds.is_empty() {
                    window.replay_debug_bounds_translated(&paint_debug_bounds, bounds.origin);
                    debug_bounds.extend(paint_debug_bounds);
                }
                let snapshot = std::rc::Rc::new(snapshot);
                let scroll_child_bounds = std::rc::Rc::new(scroll_child_bounds);
                let debug_bounds = std::rc::Rc::new(debug_bounds);
                let painted_log = std::rc::Rc::new(painted_log);
                let scale = window.scale_factor().to_bits();
                let epoch = window.scene_snapshot_epoch();
                if cacheable
                    && window.pending_asset_loads() == assets_before
                    && !motion_busy(window_key)
                {
                    PAGE_SNAPSHOTS.with(|m| {
                        m.borrow_mut().insert(
                            self.slot_key.clone(),
                            CachedPageSnapshot {
                                key: self.snap_key.clone(),
                                scale,
                                epoch,
                                snapshot: std::rc::Rc::clone(&snapshot),
                                scroll_bounds,
                                scroll_child_bounds: std::rc::Rc::clone(&scroll_child_bounds),
                                debug_bounds: std::rc::Rc::clone(&debug_bounds),
                                painted_log: std::rc::Rc::clone(&painted_log),
                            },
                        );
                    });
                } else {
                    PAGE_SNAPSHOTS.with(|m| {
                        m.borrow_mut().remove(&self.slot_key);
                    });
                }
                paint_log::replay_translated(&painted_log, bounds.origin, clip);
                window.replay_scene_snapshot_translated(&snapshot, bounds.origin, clip);
            }
            Some(SlidingPrepaint::Cached) => {
                if let Some((_, _, snapshot, _, _, _, painted_log)) = &self.cached {
                    paint_log::replay_translated(painted_log, bounds.origin, clip);
                    window.replay_scene_snapshot_translated(snapshot, bounds.origin, clip);
                }
            }
            None => {}
        }
    }
}

fn anchored_top_apps(c: &Chrome, slots: &[Option<usize>], page_height: f32) -> Option<ProfileId> {
    let [Some(first), Some(second)] = slots else {
        return None;
    };
    let current = &c.window.profile_id;
    let order = &c.state.profile_order;
    let (first, second) = (&order[*first], &order[*second]);
    if !pinned_shown() || !ardia_state::pin_share::top_apps_shared(c.state, first, second) {
        return None;
    }
    let fits = |profile: &ProfileId| {
        let cells = if profile == current {
            folders::cell_count(&c.sections.tiles)
        } else {
            let sections = model::shared_sections_for(c.state, c.window.id.as_str(), Some(profile));
            folders::cell_count(&sections.tiles)
        };
        let docked = docked_for(&format!("{}:{profile}", c.window.id));
        let player_height = crate::media::sidebar_player::player_height(c, profile, docked);
        top_apps_fit(c, cells, page_height - player_height)
    };
    (fits(first) && fits(second)).then(|| {
        if second == current {
            second.clone()
        } else {
            first.clone()
        }
    })
}

fn pages(c: &Chrome, position: f32, index: Option<usize>, page_height: f32) -> AnyElement {
    let width = c.layout.sidebar_width;
    let current = c.window.profile_id.clone();
    let order = &c.state.profile_order;
    let slots: Vec<Option<usize>> = match index {
        Some(index) => {
            let visible = visible_slots(position, order.len());
            if visible.is_empty() {
                vec![Some(index)]
            } else {
                visible.into_iter().map(Some).collect()
            }
        }
        None => vec![None],
    };
    let sliding = slots.len() > 1 || pager::paging(c.window.id.as_str());
    let anchored_profile = anchored_top_apps(c, &slots, page_height);
    let top_apps_anchored = anchored_profile.is_some();
    if !sliding {
        PAGE_SNAPSHOTS.with(|m| {
            crate::window::forget::drop_window_keys(&mut m.borrow_mut(), c.window.id.as_str())
        });
    }
    let children = slots.into_iter().filter_map(|slot| {
        let profile = match slot {
            Some(slot) => order.get(slot)?.clone(),
            None => current.clone(),
        };
        let offset = slot.map_or(0.0, |slot| (slot as f32 - position) * width);
        let slot_key = format!("{}:{profile}", c.window.id);
        let handle = scroll_edge::handle(&slot_key);
        let folding =
            crate::sidebar::group_list::fold_deficit(c.state, c.window.id.as_str(), &profile)
                .map(f32::to_bits);
        let has_plugin_sidebar = !c.window.profile_id.is_incognito()
            && crate::plugins::overlays::mounted_sidebar(&c.window.id).is_some();
        let page_active_tab = if profile == current {
            c.active
        } else {
            page_active(c, &profile)
        };
        let can_snapshot = sliding
            && !c.ui.a11y_active
            && c.ui.rename.is_none()
            && !handle.has_pending_scroll()
            && folding.is_none()
            && !has_plugin_sidebar
            && !motion_busy(c.window.id.as_str())
            && !crate::sidebar::drag::active(c)
            && !crate::sidebar::hover_card::has_overlay(c.window.id.as_str())
            && !crate::sidebar::selected_pill::active_on_page(
                c,
                &slot_key,
                page_active_tab.map(|t| &t.id),
            )
            && !crate::sidebar::live_folders::has_folders(&profile)
            && c.host.sidebar_player_tab(&c.window.id, &profile).is_none();
        if can_snapshot {
            let scroll_y = crate::scale::points(handle.offset().y).to_bits();
            let (sections_gen, active, dark, glass, text_bits, accent_bits, other_holder) =
                if profile == current {
                    (
                        c.sections.generation,
                        page_active_tab.map(|t| t.id.clone()),
                        c.look.dark,
                        c.look.glass,
                        color_bits(c.p.text),
                        color_bits(c.p.accent),
                        None,
                    )
                } else {
                    let other =
                        model::shared_sections_for(c.state, c.window.id.as_str(), Some(&profile));
                    let look = c.look.of_profile(c.state, &profile);
                    let ink = look.ink();
                    (
                        other.generation,
                        page_active_tab.map(|t| t.id.clone()),
                        ink.dark,
                        ink.glass,
                        color_bits(ink.p.text),
                        color_bits(ink.p.accent),
                        Some((other, look)),
                    )
                };
            let docked = docked_for(&slot_key);
            let snap_key = PageSnapKey {
                sections_gen,
                active,
                scroll_y,
                width: width.to_bits(),
                height: page_height.to_bits(),
                sidebar_field: c.layout.sidebar_field,
                dark,
                glass,
                balanced_top_apps: c.state.settings.balanced_top_apps,
                new_tab_at_top: new_tab_at_top(c),
                pinned_shown: pinned_shown(),
                new_tab_shown: new_tab_shown(),
                first_row_top: c.layout.first_row_top.to_bits(),
                header: c.layout.header.to_bits(),
                card_y: c.layout.card.y.to_bits(),
                toolbar: c.layout.toolbar.to_bits(),
                folding,
                docked,
                top_apps_anchored,
                recording_log: paint_log::recording(),
                text_bits,
                accent_bits,
            };
            let cached = PAGE_SNAPSHOTS.with(|m| {
                m.borrow().get(&slot_key).and_then(|entry| {
                    let valid = entry.key == snap_key
                        && entry.scale == c.ui.scale_bits
                        && entry.epoch == c.ui.snapshot_epoch;
                    valid.then(|| {
                        (
                            entry.scale,
                            entry.epoch,
                            std::rc::Rc::clone(&entry.snapshot),
                            entry.scroll_bounds,
                            std::rc::Rc::clone(&entry.scroll_child_bounds),
                            std::rc::Rc::clone(&entry.debug_bounds),
                            std::rc::Rc::clone(&entry.painted_log),
                        )
                    })
                })
            });
            let element = if cached.is_some() {
                None
            } else {
                let body = match other_holder {
                    None => page(c, &profile, page_height, top_apps_anchored, position),
                    Some((other, look)) => {
                        let look = look.ink();
                        let chrome = Chrome {
                            sections: &other,
                            active: page_active(c, &profile),
                            look,
                            p: &look.p,
                            ..*c
                        };
                        page(&chrome, &profile, page_height, top_apps_anchored, position)
                    }
                };
                Some(
                    div()
                        .size_full()
                        .px(px(sidebar::INSET))
                        .child(body)
                        .into_any_element(),
                )
            };
            return Some(
                div()
                    .id(SharedString::from(format!("sidebar-page:{profile}")))
                    .absolute()
                    .top(px(GLOW_ROOM))
                    .bottom_0()
                    .left(px(offset))
                    .w(px(width))
                    .child(CachedSlidingPage {
                        slot_key,
                        snap_key,
                        cached,
                        element,
                    })
                    .into_any_element(),
            );
        }
        PAGE_SNAPSHOTS.with(|m| {
            m.borrow_mut().remove(&slot_key);
        });
        let body = if profile == current {
            page(c, &profile, page_height, top_apps_anchored, position)
        } else {
            let other = model::shared_sections_for(c.state, c.window.id.as_str(), Some(&profile));
            let look = c.look.of_profile(c.state, &profile);
            let look = look.ink();
            let chrome = Chrome {
                sections: &other,
                active: page_active(c, &profile),
                look,
                p: &look.p,
                ..*c
            };
            page(&chrome, &profile, page_height, top_apps_anchored, position)
        };
        Some(
            div()
                .id(SharedString::from(format!("sidebar-page:{profile}")))
                .absolute()
                .top(px(GLOW_ROOM))
                .bottom_0()
                .left(px(offset))
                .w(px(width))
                .px(px(sidebar::INSET))
                .child(body)
                .into_any_element(),
        )
    });
    div()
        .id("sidebar-pages")
        .debug_selector(|| "sidebar-pages".into())
        .flex_1()
        .min_h_0()
        .relative()
        .mx(px(-sidebar::INSET))
        .mt(px(-GLOW_ROOM))
        .when(index.is_some(), |this| this.overflow_hidden())
        .children(children)
        .children(anchored_profile.map(|profile| {
            let inner = sidebar_inner_width(c);
            let grid = if profile == current {
                tile_grid(c, &profile, inner, TILES_TO_LIST)
            } else {
                let sections =
                    model::shared_sections_for(c.state, c.window.id.as_str(), Some(&profile));
                let look = c.look.of_profile(c.state, &profile);
                let ink = look.ink();
                let chrome = Chrome {
                    sections: &sections,
                    active: page_active(c, &profile),
                    look: ink,
                    p: &ink.p,
                    ..*c
                };
                tile_grid(&chrome, &profile, inner, TILES_TO_LIST)
            };
            div()
                .id("shared-top-apps")
                .absolute()
                .top(px(GLOW_ROOM + sidebar_top_gap(c)))
                .left(px(sidebar::INSET))
                .child(grid)
        }))
        .into_any_element()
}

pub(crate) fn swipe_handler(
    c: &Chrome,
    width: f32,
) -> impl Fn(&gpui::ScrollEvent, &mut Window, &mut App) + 'static {
    let emit = c.emit.clone();
    let window_id = c.window.id.clone();
    let order = c.state.profile_order.clone();
    let current = c.window.profile_id.clone();
    let enabled = c.window.kind != WindowKind::Incognito && order.len() > 1;
    let host = std::sync::Arc::clone(c.host);
    let redraw = crate::window::panes::redraw_here();
    move |event, window, cx| {
        if !enabled {
            return;
        }
        let now = crate::sidebar::motion_clock::now();
        let index = order.iter().position(|id| *id == current).unwrap_or(0);
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(delta) => {
                (crate::scale::points(delta.x), crate::scale::points(delta.y))
            }
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
        };
        if event.momentum_phase != gpui::ScrollPhase::None
            && event.gesture_phase == gpui::ScrollPhase::None
        {
            with_pager(window_id.as_str(), |pager| {
                if matches!(
                    event.momentum_phase,
                    gpui::ScrollPhase::Ended | gpui::ScrollPhase::Cancelled
                ) {
                    pager.momentum_ended();
                }
            });
            return;
        }
        let gesture = match event.gesture_phase {
            gpui::ScrollPhase::MayBegin => Some(Phase::Prepare),
            gpui::ScrollPhase::Began => Some(Phase::Started),
            gpui::ScrollPhase::Changed | gpui::ScrollPhase::Stationary => Some(Phase::Moved),
            gpui::ScrollPhase::Ended => Some(Phase::Ended),
            gpui::ScrollPhase::Cancelled => Some(Phase::Cancelled),
            gpui::ScrollPhase::None => match (event.delta, event.touch_phase) {
                (ScrollDelta::Pixels(_), TouchPhase::Started) => Some(Phase::Started),
                (ScrollDelta::Pixels(_), TouchPhase::Ended) => Some(Phase::Ended),
                (ScrollDelta::Pixels(_), TouchPhase::Moved)
                    if with_pager(window_id.as_str(), |pager| pager.tracking()) =>
                {
                    Some(Phase::Moved)
                }
                _ => None,
            },
        };
        let wheel = gesture.is_none();
        let lines = matches!(event.delta, ScrollDelta::Lines(_));
        let target = match gesture {
            Some(phase) => {
                let (outcome, moving) = with_pager(window_id.as_str(), |pager| {
                    let outcome =
                        pager.swipe_at(phase, dx, dy, width, order.len(), now, event.timestamp);
                    (outcome, pager.moving())
                });
                if outcome.detent {
                    host.haptic_alignment();
                }
                if moving || matches!(phase, Phase::Ended | Phase::Cancelled) {
                    redraw.run(window, cx);
                }
                outcome.target
            }
            None => {
                if dx.abs() <= dy.abs() {
                    return;
                }
                with_pager(window_id.as_str(), |pager| pager.wheel(dx, lines, now)).and_then(
                    |step| {
                        let next = index as i64 + i64::from(step);
                        usize::try_from(next).ok().filter(|n| *n < order.len())
                    },
                )
            }
        };
        let Some(target) = target.filter(|target| *target != index) else {
            return;
        };
        let Some(profile) = order.get(target) else {
            return;
        };
        if wheel && lines {
            ardia_telemetry::counts::count("profile_wheel_line_pages");
        }
        with_pager(window_id.as_str(), |pager| {
            if wheel {
                pager.page_to(profile, target, now, true);
            } else {
                pager.note_switch(profile);
            }
        });
        emit.send(
            Msg::Store(ardia_state::Action::SwitchProfile {
                window: window_id.clone(),
                profile: profile.clone(),
            }),
            window,
            cx,
        );
        window.refresh();
    }
}

type SwipeHandler = std::rc::Rc<dyn Fn(&gpui::ScrollEvent, &mut Window, &mut App)>;

fn stray_gestures(window_key: String, swipe: SwipeHandler) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let window_key = window_key.clone();
                    let swipe = swipe.clone();
                    window.on_mouse_event(move |event: &gpui::ScrollEvent, phase, window, cx| {
                        if !phase.bubble() || bounds.contains(&event.position) {
                            return;
                        }
                        let engaged = with_pager(&window_key, |pager| pager.engaged());
                        if engaged {
                            if crate::sidebar::pager::stray_phase(
                                event.gesture_phase,
                                event.touch_phase,
                            )
                            .is_none()
                            {
                                return;
                            }
                            let mut stray = event.clone();
                            if matches!(
                                stray.gesture_phase,
                                gpui::ScrollPhase::MayBegin | gpui::ScrollPhase::Began
                            ) {
                                stray.gesture_phase = gpui::ScrollPhase::Cancelled;
                            }
                            swipe(&stray, window, cx);
                        } else if event.gesture_phase == gpui::ScrollPhase::None
                            && matches!(
                                event.momentum_phase,
                                gpui::ScrollPhase::Ended | gpui::ScrollPhase::Cancelled
                            )
                        {
                            swipe(event, window, cx);
                        }
                    });
                },
            )
            .size_full(),
        )
        .into_any_element()
}

pub fn sidebar_body(c: &Chrome) -> AnyElement {
    let now = crate::sidebar::motion_clock::now();
    let arc = c.layout.sidebar_field;
    let index = paging_index(c);
    let window_key = c.window.id.as_str().to_owned();
    let (position, pager_moving) = with_pager(&window_key, |pager| {
        let position = pager.sync(&c.window.profile_id, index, now);
        (position, pager.animating())
    });
    let field = if arc {
        ARC_FIELD_ROW + ARC_FIELD_GAP
    } else {
        0.0
    };
    let page_height = (c.layout.height - c.layout.header - field - footer_height(c)).max(0.0);
    let frames = Frames::for_motion(pager_moving, footer_moving(&window_key, now));
    let swipe: SwipeHandler = std::rc::Rc::new(swipe_handler(c, c.layout.sidebar_width));
    let surface = c;
    let ink = c.ink();
    let c = &ink;
    mouse_buttons::switch_profiles(div().id("sidebar-body"), c)
        .size_full()
        .flex()
        .flex_col()
        .px(px(sidebar::INSET))
        .text_color(c.p.text)
        .on_scroll({
            let swipe = swipe.clone();
            move |event, window, cx| swipe(event, window, cx)
        })
        .can_drop({
            let key = window_key.clone();
            move |_, _, _| drag::live_drag(&key).is_some()
        })
        .on_drop({
            let drops = drag::DropContext::new(c);
            move |dropped: &crate::window::chrome::TabDrag, window, cx| {
                drops.drop(dropped, window, cx)
            }
        })
        .child(list_motion::pass_probe(&window_key))
        .child(stray_gestures(window_key, swipe))
        .child(header(c))
        .when(arc, |this| this.child(address_field(c)))
        .child(pages(c, position, index, page_height))
        .children(footer(c, position))
        .child(frames)
        .child(folders::folder_panel(
            surface,
            &surface.sections.tiles,
            surface.layout.first_row_top,
        ))
        .children(drag::pin_slot_overlay(surface))
        .into_any_element()
}

pub fn docked_sidebar(c: &Chrome, rect: Rect) -> AnyElement {
    drag::note_sidebar(c.window.id.as_str(), Some((rect.x, rect.w)));
    div()
        .id("sidebar")
        .debug_selector(|| "sidebar".into())
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .child(sidebar_body(c))
        .into_any_element()
}

pub const PEEK_SHADOW_Y: f32 = 6.0;
pub const PEEK_SHADOW_RADIUS: f32 = 20.0;

pub fn floating_sidebar(
    c: &Chrome,
    rect: Rect,
    window_active: bool,
    keep_vibrancy_active: bool,
    window_controls: Vec<AnyElement>,
) -> AnyElement {
    drag::note_sidebar(c.window.id.as_str(), Some((rect.x, rect.w)));
    let radius = c.layout.frame.peek.radius;
    let emit = c.emit.clone();
    let window_size = [c.layout.width, c.layout.height];
    let backdrop =
        peek_backdrop::peek_backdrop(&c.look.treatment, window_active, window_size, rect);
    let fallback = crate::primitives::theme_bridge::themed_fill(
        &c.look.treatment,
        window_size,
        crate::primitives::theme_bridge::vibrancy_under(c.look.dark),
    );
    let fades = !c.layout.sidebar_shows_address();
    let shown = c.layout.peek_shown();
    let vibrancy_state = if keep_vibrancy_active {
        gpui::VisualEffectState::Active
    } else {
        gpui::VisualEffectState::FollowsWindowActiveState
    };
    div()
        .id("peek-sidebar")
        .debug_selector(|| "peek-sidebar".into())
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .rounded(px(radius))
        .occlude()
        .child(crate::content::web_slot::page_hole(radius))
        .shadow(vec![crate::primitives::controls::shadow(
            gpui::black().opacity(c.look.theme.roles.panel_shadow_opacity),
            PEEK_SHADOW_Y,
            PEEK_SHADOW_RADIUS,
        )])
        .when(fades, |this| this.opacity(shown).opacity_group())
        .on_hover(move |hovered, window, cx| emit.send(Msg::PeekHover(*hovered), window, cx))
        .on_drop::<crate::bookmarks_bar::BarDrag>(crate::bookmarks_bar::drop_on_floating_sidebar(c))
        .child(
            gpui::visual_effect(backdrop.material)
                .id("peek-sidebar-backdrop")
                .debug_selector(|| "peek-sidebar-backdrop".into())
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .state(vibrancy_state)
                .emphasized(true)
                .appearance(backdrop.appearance)
                .layers(backdrop.layers)
                .bg(fallback.under),
        )
        .child(sidebar_body(c))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .border(px(0.5))
                .border_color(crate::primitives::theme_bridge::hsla(
                    c.look.theme.roles.panel_border,
                )),
        )
        .children(window_controls)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn sidebar_scroll_cadence_and_list_scrolling() {
        let t0 = Instant::now();
        let mut c = ScrollCadence::default();
        for (ms, y, key, want) in [
            (0, 0.0, "w:a", Some("sidebar_scrolls")),
            (16, 10.0, "w:a", None),
            (32, 20.0, "w:a", None),
            (100, 30.0, "w:a", Some("sidebar_scroll_stalls")),
            (150, 31.0, "w:a", None),
            (200, 32.0, "w:a", None),
            (216, 33.0, "w:a", None),
            (300, 40.0, "w:a", None),
            (316, 50.0, "w:b", None),
            (332, 60.0, "w:b", None),
            (380, 70.0, "w:b", Some("sidebar_scroll_stalls")),
            (1000, 80.0, "w:b", Some("sidebar_scrolls")),
        ] {
            assert_eq!(c.scrolled(t0 + Duration::from_millis(ms), y, key), want);
        }
        let sharing = crate::tests::sharing::on("sidebar-list-scrolls");
        let (window, key) = ("sidebar-scroll-test", "sidebar-scroll-test:p");
        assert!(!list_scrolling(window, key, 0.0, t0) && !list_scrolling(window, key, 0.0, t0));
        assert!(scroll_hold::settle_left(window, t0).is_zero());
        let moved = t0 + Duration::from_millis(5);
        assert!(list_scrolling(window, key, 12.0, moved));
        assert_eq!(sharing.taken("sidebar_scrolls"), 1);
        assert_eq!(
            scroll_hold::settle_left(window, moved),
            scroll_hold::ROWS_SETTLE
        );
        forget_window(window);
    }

    #[test]
    fn layout_docking_glow_field_buttons_and_visible_slots() {
        assert!(tiles_fit_dock(0, 222.0, 100.0, 8.0, false));
        assert!(tiles_fit_dock(5, 222.0, 800.0, 8.0, false));
        assert!(!tiles_fit_dock(40, 222.0, 400.0, 8.0, false));
        assert!(tiles_fit_dock(5, 300.0, 160.0, 0.0, false));
        assert!(!tiles_fit_dock(5, 300.0, 160.0, 0.0, true));
        assert_eq!(grid_height(5, 222.0, false), 2.0 * 41.0 + 6.0);
        assert_eq!(grid_height(5, 300.0, false), 41.0);
        assert_eq!(grid_height(5, 300.0, true), 2.0 * 41.0 + 6.0);
        assert_eq!(list_glow_room(false, 3.0, false), GLOW_ROOM);
        assert_eq!(list_glow_room(true, 3.0, false), 3.0);
        assert_eq!(list_glow_room(true, -2.0, false), 0.0);
        assert_eq!(list_glow_room(false, 0.0, true), TILES_TO_LIST);
        assert_eq!(list_glow_room(true, 0.0, true), 0.0);
        assert_eq!(
            (list_side_room(true), list_side_room(false)),
            (GLOW_ROOM, 0.0)
        );
        assert!(docked_after(false, 11.0) && !docked_after(false, 12.0));
        assert!(docked_after(true, 0.5) && !docked_after(true, 1.0));
        let fb = |a, h, i| {
            let b = field_buttons(a, h, i);
            (b.leading, b.page, b.site_controls)
        };
        assert_eq!(fb(false, false, false), (false, false, false));
        assert_eq!(fb(false, true, false), (false, true, true));
        assert_eq!(fb(false, true, true), (true, true, false));
        assert_eq!(fb(true, false, false), (true, true, false));
        assert_eq!(visible_slots(1.0, 4), vec![1]);
        assert_eq!(visible_slots(1.5, 4), vec![1, 2]);
        assert_eq!(visible_slots(-0.2, 4), vec![0]);
    }
}
