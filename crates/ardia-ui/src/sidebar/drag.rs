use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::scale::px;
use ardia_state::model::{Orientation, TabPin};
use ardia_state::tabs::Tab;
use ardia_state::{Action, GroupId, TabId};
use ardia_theme::RgbaColor;
use ardia_theme::color::{from_oklab, oklab};
use ardia_theme::layout::sidebar;
use gpui::{
    AnchoredPositionMode, AnimationExt, AnyElement, App, Bounds, Context, DragMoveEvent,
    FontWeight, Hsla, IntoElement, ParentElement, Pixels, Point, Render, Styled, Window, anchored,
    deferred, div, point, prelude::*,
};

use crate::look::Palette;
use crate::msg::{Emit, Msg};
use crate::primitives::controls::shadow;
use crate::primitives::fade_label::fade_label;
use crate::primitives::favicon::{Favicon, render_favicon};
use crate::primitives::icons::{Icon, icon};
use crate::primitives::theme_bridge::hsla;
use crate::sidebar::drag_motion::{
    self, Lane, Metrics, Preview, Room, RoomKey, RowFrame, aim_preview, aim_rows, aim_section,
    gap_beside, pins_a_row, room_targets, split_hit,
};
use crate::sidebar::pinned_grid::{DeviceScale, GridFit, fitted_grid};
use crate::sidebar::row_look::{self, SidebarTokens};
use crate::window::chrome::{Chrome, TabDrag};

pub const PIN_ZONE_HYSTERESIS: f32 = 6.0;
pub const PIN_ZONE_SLOP: f32 = 6.0;
pub const SPLIT_HOLD_MS: u64 = 250;
pub const SPLIT_STAGE_MS: u64 = 900;
pub const HELD_BAND: f32 = 0.1;
pub const SPLIT_REST_SLOP: f32 = 4.0;
pub const PANE_ZONE_SLOP: f32 = 6.0;
pub const SPLIT_GAP: f32 = 14.0;
pub const EDGE_BAND: f32 = 24.0;
pub const EDGE_REACH: f32 = 32.0;
pub const EDGE_SLOP: f32 = 10.0;
pub const EDGE_HOLD_MS: u64 = 320;
pub const EDGE_GLOW_WIDTH: f32 = 36.0;
pub const GHOST_OPACITY: f32 = 0.96;
pub const GHOST_STEP_DEEPER: f64 = 0.07;
pub const GHOST_STEP_LIGHTER: f64 = 0.015;
pub const TILE_GHOST_POINTER: f32 = 0.37;
pub const DRAG_GHOST_SHADOW: (f32, f32, f32, f32) = (0.45, 0.18, 10.0, 4.0);
pub const GHOST_CLIP_ROOM: f32 = DRAG_GHOST_SHADOW.2 * 3.0 + DRAG_GHOST_SHADOW.3 * 2.0;
pub const SPLIT_ROW_PREFIX: &str = "~split:";
pub const GHOST_BADGE_OFFSET: (f32, f32) = (-6.0, -4.0);

pub fn split_row_key(split: &str) -> TabId {
    TabId::from(format!("{SPLIT_ROW_PREFIX}{split}").as_str())
}

pub fn split_row_id(key: &TabId) -> Option<&str> {
    key.as_str().strip_prefix(SPLIT_ROW_PREFIX)
}

pub fn folded_group_id(key: &TabId) -> Option<&str> {
    key.as_str().strip_prefix(FOLDED_GROUP_PREFIX)
}

const FOLDED_GROUP_PREFIX: &str = "~group:";

#[derive(Clone, Debug, PartialEq)]
pub struct FoldedHead {
    pub first: TabId,
    pub members: Rc<[TabId]>,
    pub last: TabId,
    pub parent: Option<GroupId>,
    pub collapsed: bool,
}

impl FoldedHead {
    pub fn above(&self, moving: impl Fn(&TabId) -> bool) -> Option<&TabId> {
        self.members.iter().find(|tab| !moving(tab))
    }
}

fn in_a_group(
    groups: &HashMap<TabId, GroupId>,
    folded: &HashMap<TabId, FoldedHead>,
    tab: &TabId,
) -> bool {
    groups.contains_key(tab) || folded.values().any(|head| head.members.contains(tab))
}

pub type FoldedHeads = Rc<HashMap<TabId, FoldedHead>>;

pub fn drags_split(s: &DragState) -> bool {
    s.dragging
        .as_ref()
        .is_some_and(|t| split_row_id(t).is_some())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitRow {
    pub panes: Vec<TabId>,
    pub size: usize,
    pub stacked: bool,
}

impl SplitRow {
    pub fn full(&self) -> bool {
        self.size >= ardia_state::splits::MAX_SPLIT_PANES
    }
}

pub type SplitRows = Rc<HashMap<TabId, SplitRow>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitHalf {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropSpot {
    BeforeRow(TabId),
    AfterRow(TabId),
    RowsEnd,
    PinnedEnd,
    Tile(usize),
    Folder(TabId, usize),
    Split(TabId, SplitHalf),
    Group(TabId),
    Pane(TabId, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneDrag {
    pub split: TabId,
    pub panes: Rc<Vec<TabId>>,
    pub from: usize,
    pub lead: f32,
    pub content: f32,
}

impl PaneDrag {
    pub fn pitch(&self, count: usize) -> (f32, f32) {
        let gap = f32::from(px(PANE_GAP));
        let count = count.max(1) as f32;
        let width = ((self.content - gap * (count - 1.0)) / count).max(0.0);
        (width, width + gap)
    }

    pub fn index_at(&self, x: f32) -> usize {
        let (_, pitch) = self.pitch(self.panes.len());
        let gap = f32::from(px(PANE_GAP));
        let slot = ((x - self.lead + gap / 2.0) / pitch.max(1.0)).floor();
        (slot.max(0.0) as usize).min(self.panes.len().saturating_sub(1))
    }

    pub fn dragged(&self) -> Option<&TabId> {
        self.panes.get(self.from)
    }

    pub fn order_at(&self, index: usize) -> Vec<TabId> {
        let Some(dragged) = self.dragged() else {
            return self.panes.to_vec();
        };
        let mut order: Vec<TabId> = self
            .panes
            .iter()
            .filter(|p| *p != dragged)
            .cloned()
            .collect();
        order.insert(index.min(order.len()), dragged.clone());
        order
    }

    pub fn targets(&self, spot: Option<&DropSpot>) -> Vec<(TabId, f32, f32)> {
        let rest: Vec<&TabId> = self
            .panes
            .iter()
            .filter(|p| Some(*p) != self.dragged())
            .collect();
        let slot = match spot {
            Some(DropSpot::Pane(key, index)) if *key == self.split => Some(*index),
            _ => None,
        };
        let count = rest.len() + usize::from(slot.is_some());
        let (width, pitch) = self.pitch(count);
        rest.into_iter()
            .enumerate()
            .map(|(i, pane)| {
                let at = match slot {
                    Some(slot) if i >= slot => i + 1,
                    _ => i,
                };
                (pane.clone(), at as f32 * pitch, width)
            })
            .collect()
    }
}

pub const PANE_GAP: f32 = drag_motion::PANE_GAP;

#[derive(Clone, Copy, Debug)]
pub struct PaneSlot {
    pub x: drag_motion::Slide,
    pub w: drag_motion::Slide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragKind {
    Row,
    Tile,
    Group,
}

#[derive(Clone, Debug)]
struct SplitRest {
    target: TabId,
    at: Point<Pixels>,
    since: Instant,
    armed: bool,
    split: bool,
    due: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileHop {
    Icon(ardia_state::ProfileId),
    Edge,
}

pub fn profile_shown(
    s: &mut DragState,
    profile: &ardia_state::ProfileId,
) -> Option<Option<crate::press_telemetry::DragProfileHold>> {
    use crate::press_telemetry::DragProfileHold;
    let hop = s.profile_hop.take();
    (s.dragging.is_some() && s.home.is_some()).then(|| match hop {
        Some(ProfileHop::Icon(id)) if id == *profile => Some(DragProfileHold::Icon),
        Some(ProfileHop::Edge) => Some(DragProfileHold::Edge),
        _ => None,
    })
}

pub fn note_profile_shown(window: &str, profile: &ardia_state::ProfileId) {
    if let Some(by) = with_drag(window, |s| profile_shown(s, profile)) {
        crate::press_telemetry::note_drag_profile_switch(by);
    }
}

#[derive(Clone, Debug, Default)]
pub struct DragState {
    pub dragging: Option<TabId>,
    pub kind: Option<DragKind>,
    pub spot: Option<DropSpot>,
    pub over_tiles: bool,
    pub edge: Option<Edge>,
    edge_since: Option<Instant>,
    edge_spent: bool,
    rest: Option<SplitRest>,
    pub order: Rc<Vec<TabId>>,
    pub external_at: Option<Instant>,
    pub pointer: Option<Point<Pixels>>,
    pub press: Option<Point<Pixels>>,
    pub grab: Point<Pixels>,
    pub lifted: bool,
    pub frames: Rc<Vec<RowFrame>>,
    pub source: Option<RowFrame>,
    pub gap: Option<DropSpot>,
    pub room: Room,
    pub preview: Option<Preview>,
    pub tiles: Option<Bounds<Pixels>>,
    pub tiles_floor: f32,
    pub list_top: Option<f32>,
    pub pinned_tail: Option<f32>,
    pub pin_zone: bool,
    pub tile_target: Option<f32>,
    pub pin_gap: Option<drag_motion::Slide>,
    pub sidebar_px: Option<(f32, f32)>,
    pub lanes: Option<LaneTables>,
    pub scroll: Option<gpui::ScrollHandle>,
    pub scroll_base: f32,
    pub scrolling: bool,
    pub ghost: Option<Rc<Ghost>>,
    pub on_page: bool,
    pub page_target: bool,
    pub into: Option<ardia_state::GroupId>,
    pub hold: Option<FolderHold>,
    pub group: Option<ardia_state::GroupId>,
    pub group_members: Rc<HashSet<TabId>>,
    pub group_height: f32,
    pub group_tops: Rc<Vec<(GroupId, f32)>>,
    pub folder: Option<(String, Rc<Vec<TabId>>)>,
    pub home: Option<ardia_state::ProfileId>,
    pub over_profile: Option<ardia_state::ProfileId>,
    pub profile_hold: Option<(ardia_state::ProfileId, Instant)>,
    pub profile_hop: Option<ProfileHop>,
    pub moving: Rc<Vec<TabId>>,
    pub page: Option<ardia_state::ProfileId>,
    pub relift: bool,
    pub relift_queued: bool,
    pub serial: u64,
    pub hold_groups: bool,
    pub group_preview: Option<Preview>,
    pub pane: Option<PaneDrag>,
    pub pane_slots: HashMap<TabId, PaneSlot>,
}

pub fn begin_folder(window: &str, folder: &str, members: Vec<TabId>) {
    with_drag(window, |s| {
        s.folder = Some((folder.to_owned(), Rc::new(members)))
    });
}

pub fn dragged_folder(window: &str) -> Option<String> {
    with_drag(window, |s| {
        s.dragging.as_ref()?;
        s.folder.as_ref().map(|(id, _)| id.clone())
    })
}

pub fn begin_group(
    window: &str,
    group: &ardia_state::GroupId,
    members: HashSet<TabId>,
    height: f32,
) {
    with_drag(window, |s| {
        s.group = Some(group.clone());
        s.group_members = Rc::new(members);
        s.group_height = height;
    });
}

pub fn dragged_group(window: &str) -> Option<ardia_state::GroupId> {
    with_drag(window, |s| {
        s.dragging.as_ref()?;
        s.group.clone()
    })
}

pub const FOLDER_HOLD_MS: u64 = 400;
pub const FOLDER_REACH: f32 = 0.3;
pub const FOLDER_REACH_HELD: f32 = 0.45;

#[derive(Clone, Debug, PartialEq)]
pub struct FolderHold {
    pub head: TabId,
    pub since: Instant,
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilePart {
    Gap,
    Centre,
    Before,
    After,
}

#[allow(clippy::too_many_arguments)]
pub fn tile_part(
    grid: Bounds<Pixels>,
    slot: usize,
    gap: Option<usize>,
    fit: GridFit,
    pointer: Point<Pixels>,
    folders: bool,
    held: bool,
) -> (Option<usize>, TilePart) {
    let Some(gap) = gap.filter(|g| *g != slot) else {
        return (None, TilePart::Gap);
    };
    let index = if slot < gap { slot } else { slot - 1 };
    let columns = fit.columns.max(1);
    let scale = f32::from(px(1.0));
    let (width, tile_gap, height) = (fit.width, fit.gap, fit.height);
    let x = (f32::from(pointer.x) - f32::from(grid.origin.x)) / scale;
    let y = (f32::from(pointer.y) - f32::from(grid.origin.y)) / scale;
    let mid = (slot % columns) as f32 * (width + tile_gap) + width / 2.0;
    let top = (slot / columns) as f32 * (height + tile_gap);
    let reach = if held {
        FOLDER_REACH_HELD
    } else {
        FOLDER_REACH
    };
    let centre = folders
        && (x - mid).abs() < width * reach
        && (y - (top + height / 2.0)).abs() <= (height + tile_gap) / 2.0;
    let part = if centre {
        TilePart::Centre
    } else if x < mid {
        TilePart::Before
    } else {
        TilePart::After
    };
    (Some(index), part)
}

pub const EXTERNAL_HOLD_MS: u64 = 400;

impl DragState {
    pub fn preview_moving(&self, now: Instant) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|p| p.shown.moving(now) || p.to_left.moving(now))
    }

    pub fn live(&self) -> bool {
        self.dragging.is_some()
            || self.external_at.is_some_and(|at| {
                crate::sidebar::motion_clock::since(at) < Duration::from_millis(EXTERNAL_HOLD_MS)
            })
    }
}

pub fn external_moved(
    window: &str,
    bounds: Bounds<Pixels>,
    pointer: Point<Pixels>,
    target: Option<&TabId>,
    win: &mut Window,
) {
    if !bounds.contains(&pointer) {
        return;
    }
    let changed = with_drag(window, |s| {
        let gap_above = target.is_some_and(|t| s.spot == Some(DropSpot::BeforeRow(t.clone())));
        let spot = match target {
            Some(tab) => row_spot(bounds, gap_above, pointer, tab),
            None => DropSpot::RowsEnd,
        };
        let changed = s.spot.as_ref() != Some(&spot) || !s.live();
        s.spot = Some(spot);
        s.over_tiles = false;
        s.external_at = Some(crate::sidebar::motion_clock::now());
        changed
    });
    if changed {
        win.refresh();
    }
}

pub fn external_live(c: &Chrome) -> bool {
    with_drag(c.window.id.as_str(), |s| s.dragging.is_none() && s.live())
}

pub fn external_index(window: &str, tab_ids: &[TabId]) -> Option<usize> {
    let spot = with_drag(window, |s| {
        let spot = s.spot.clone().filter(|_| s.live());
        if s.dragging.is_none() {
            s.spot = None;
            s.external_at = None;
        }
        spot
    });
    match spot? {
        DropSpot::BeforeRow(t) => tab_ids.iter().position(|id| *id == t),
        DropSpot::AfterRow(t) => tab_ids.iter().position(|id| *id == t).map(|i| i + 1),
        _ => None,
    }
}

thread_local! {
    static DRAGS: RefCell<HashMap<String, DragState>> = RefCell::new(HashMap::new());
}

pub fn with_drag<R>(window: &str, f: impl FnOnce(&mut DragState) -> R) -> R {
    DRAGS.with(|drags| f(drags.borrow_mut().entry(window.to_owned()).or_default()))
}

pub fn snapshot(c: &Chrome) -> DragState {
    with_drag(c.window.id.as_str(), |s| s.clone())
}

pub fn active(c: &Chrome) -> bool {
    with_drag(c.window.id.as_str(), |s| s.dragging.is_some())
}

pub fn is_dragged(c: &Chrome, tab: &TabId) -> bool {
    with_drag(c.window.id.as_str(), |s| {
        s.lifted && s.dragging.as_ref() == Some(tab)
    })
}

pub fn live_drag(window: &str) -> Option<TabId> {
    with_drag(window, |s| s.dragging.clone())
}

thread_local! {
    static LAST_FRAME: std::cell::Cell<(u64, bool)> = const { std::cell::Cell::new((0, false)) };
}

pub fn note_frame() {
    let built = crate::sidebar::tab_row::rows_built();
    let (before, lifted) = LAST_FRAME.with(|last| last.replace((built, lifted_anywhere())));
    if lifted {
        crate::press_telemetry::note_drag_frame(built.saturating_sub(before));
    }
}

pub fn needs_every_row(window: &str) -> bool {
    with_drag(window, |s| s.dragging.is_some() && (!s.lifted || s.relift))
}

pub fn lifted_anywhere() -> bool {
    DRAGS.with(|drags| {
        drags
            .borrow()
            .values()
            .any(|s| s.dragging.is_some() && s.lifted)
    })
}

pub fn note_page(window: &str, on_page: bool, target: bool) -> bool {
    with_drag(window, |s| {
        let target = on_page && target;
        let changed = s.dragging.is_some() && (s.on_page != on_page || s.page_target != target);
        if s.dragging.is_some() {
            s.on_page = on_page;
            s.page_target = target;
        }
        changed
    })
}

pub fn into_group_band(top: f32, height: f32, y: f32) -> bool {
    (y - (top + height / 2.0)).abs() < height / 3.0
}

pub fn snapshot_into(window: &str) -> Option<ardia_state::GroupId> {
    with_drag(window, |s| s.into.clone())
}

pub fn header_shown_shift(window: &str, group: &GroupId) -> f32 {
    with_drag(window, |s| {
        if !s.lifted {
            return 0.0;
        }
        let Some(top) = s
            .group_tops
            .iter()
            .find(|(g, _)| g == group)
            .map(|(_, top)| *top)
        else {
            return 0.0;
        };
        let anchor = |tab: &TabId| s.frames.iter().find(|f| &f.tab == tab).map(|f| f.top);
        let pinned = s.list_top.is_some_and(|list_top| top < list_top);
        let above = |key: &RoomKey| match key {
            RoomKey::Above(t) => anchor(t).is_some_and(|at| at <= top),
            RoomKey::Below(t) => drag_motion::group_tail(&s.frames, t).is_some_and(|f| f.top < top),
            RoomKey::PinnedEnd => !pinned,
            RoomKey::Source => s
                .source
                .as_ref()
                .map(|f| f.top)
                .or_else(|| {
                    let dragged = s.group.as_ref()?;
                    s.group_tops
                        .iter()
                        .find(|(g, _)| g == dragged)
                        .map(|(_, at)| *at)
                })
                .is_some_and(|at| at < top),
            RoomKey::End => false,
        };
        let now = crate::sidebar::motion_clock::now();
        s.room
            .still_to_move(now)
            .filter(|(key, _)| above(key))
            .map(|(_, left)| left)
            .sum()
    })
}

pub fn note_into(window: &str, group: Option<ardia_state::GroupId>) -> bool {
    let changed = with_drag(window, |s| {
        if s.dragging.is_none() || s.into == group {
            return false;
        }
        s.into = group;
        true
    });
    if changed {
        note_drop_aim(window);
    }
    changed
}

pub fn end(window: &str) {
    with_drag(window, |s| {
        *s = DragState {
            sidebar_px: s.sidebar_px,
            ..DragState::default()
        }
    });
    crate::primitives::haptics::forget_aim(&format!("sidebar:{window}"));
}

pub fn cancel(window: &str, win: &mut Window, cx: &mut App) -> bool {
    let state = with_drag(window, |s| s.clone());
    let Some(tab) = state.dragging.clone() else {
        return false;
    };
    settle_after(window, &tab, &state, true, None);
    end(window);
    cx.stop_active_drag(win);
    true
}

thread_local! {
    static PRESSES: RefCell<HashMap<String, Point<Pixels>>> = RefCell::new(HashMap::new());
    static SERIALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn drag_serial(window: &str) -> Option<u64> {
    with_drag(window, |s| s.dragging.is_some().then_some(s.serial))
}

pub fn note_press(window: &str, at: Point<Pixels>) {
    PRESSES.with(|p| p.borrow_mut().insert(window.to_owned(), at));
}

thread_local! {
    static WHOLE_SPLIT_PRESSES: RefCell<HashMap<String, Rc<std::cell::Cell<bool>>>> =
        RefCell::new(HashMap::new());
}

pub(crate) fn forget_window(window: &str) {
    DRAGS.with(|drags| crate::window::forget::drop_window_keys(&mut drags.borrow_mut(), window));
    PRESSES
        .with(|presses| crate::window::forget::drop_window_keys(&mut presses.borrow_mut(), window));
    WHOLE_SPLIT_PRESSES
        .with(|presses| crate::window::forget::drop_window_keys(&mut presses.borrow_mut(), window));
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    vec![
        (
            "drag::DRAGS",
            DRAGS.with(|drags| crate::window::forget::count_window_keys(&drags.borrow(), window)),
        ),
        (
            "drag::PRESSES",
            PRESSES.with(|presses| {
                crate::window::forget::count_window_keys(&presses.borrow(), window)
            }),
        ),
        (
            "drag::WHOLE_SPLIT_PRESSES",
            WHOLE_SPLIT_PRESSES.with(|presses| {
                crate::window::forget::count_window_keys(&presses.borrow(), window)
            }),
        ),
    ]
}

pub fn press_picks_whole_split(window: &str) -> Rc<std::cell::Cell<bool>> {
    WHOLE_SPLIT_PRESSES.with(|presses| {
        presses
            .borrow_mut()
            .entry(window.to_owned())
            .or_insert_with(|| Rc::new(std::cell::Cell::new(false)))
            .clone()
    })
}

pub fn begin(
    window: &str,
    tab: &TabId,
    kind: DragKind,
    drops: &DropContext,
    grab: Point<Pixels>,
    ghost: &Ghost,
) {
    DROP_TABLES.with(|cell| *cell.borrow_mut() = None);
    drag_motion::clear_settle(window);
    let press = PRESSES.with(|p| p.borrow_mut().remove(window));
    crate::press_telemetry::note_drag_began();
    with_drag(window, |s| {
        *s = DragState {
            sidebar_px: s.sidebar_px,
            dragging: Some(tab.clone()),
            kind: Some(kind),
            order: drops.order.clone(),
            press,
            grab,
            lanes: Some((
                drops.pins.clone(),
                drops.groups.clone(),
                drops.splits.clone(),
                drops.folded.clone(),
            )),
            scroll: Some(crate::sidebar::scroll_edge::handle(&format!(
                "{window}:{}",
                drops.profile
            ))),
            ghost: Some(Rc::new(ghost.clone())),
            home: Some(drops.profile.clone()),
            moving: Rc::new(drops.moving_with(tab)),
            serial: SERIALS.with(|serial| {
                serial.set(serial.get() + 1);
                serial.get()
            }),
            hold_groups: drops.hold_groups,
            ..DragState::default()
        };
    });
}

pub fn begin_pane(window: &str, pane: PaneDrag) {
    with_drag(window, |s| {
        s.moving = Rc::new(Vec::new());
        s.pane = Some(pane);
    });
}

pub fn dragged_pane(window: &str) -> Option<PaneDrag> {
    with_drag(window, |s| {
        s.dragging.as_ref()?;
        s.pane.clone().filter(|_| s.lifted)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneRoom {
    pub dragged: TabId,
    pub slots: Vec<(TabId, f32, f32)>,
    pub moving: bool,
}

pub fn pane_room(c: &Chrome, key: &TabId) -> Option<PaneRoom> {
    let now = crate::sidebar::motion_clock::now();
    with_drag(c.window.id.as_str(), |s| {
        let pane = s.pane.as_ref().filter(|p| s.lifted && &p.split == key)?;
        let dragged = pane.dragged()?.clone();
        let mut moving = false;
        let slots = pane
            .panes
            .iter()
            .filter(|p| **p != dragged)
            .filter_map(|p| {
                let slot = s.pane_slots.get(p)?;
                moving |= slot.x.moving(now) || slot.w.moving(now);
                Some((p.clone(), slot.x.value(now), slot.w.value(now)))
            })
            .collect();
        Some(PaneRoom {
            dragged,
            slots,
            moving,
        })
    })
}

fn aim_pane_slots(s: &mut DragState, now: Instant) -> bool {
    let Some(pane) = s.pane.clone() else {
        return false;
    };
    let (width, pitch) = pane.pitch(pane.panes.len());
    let mut moved = false;
    for (tab, x, w) in pane.targets(s.spot.as_ref()) {
        let at = pane.panes.iter().position(|p| *p == tab).unwrap_or(0);
        let slot = s.pane_slots.entry(tab).or_insert_with(|| PaneSlot {
            x: drag_motion::Slide::resting(at as f32 * pitch, drag_motion::ROOM_OMEGA),
            w: drag_motion::Slide::resting(width, drag_motion::ROOM_OMEGA),
        });
        moved |= slot.x.aim(x, now);
        moved |= slot.w.aim(w, now);
    }
    moved
        || s.pane_slots
            .values()
            .any(|slot| slot.x.moving(now) || slot.w.moving(now))
}

pub fn group_hold(c: &Chrome, key: &TabId) -> Option<(f32, bool)> {
    let now = crate::sidebar::motion_clock::now();
    with_drag(c.window.id.as_str(), |s| {
        let p = s.group_preview.as_ref().filter(|p| &p.tab == key)?;
        let shown = p.shown.value(now);
        let moving = p.shown.moving(now);
        (shown > 0.0 || moving).then_some((shown, moving))
    })
}

pub fn follow_page(
    s: &mut DragState,
    profile: &ardia_state::ProfileId,
    lanes: LaneTables,
    order: Rc<Vec<TabId>>,
    scroll: gpui::ScrollHandle,
) -> bool {
    if s.dragging.is_none() || !s.lifted {
        return false;
    }
    if s.page.as_ref().or(s.home.as_ref()) == Some(profile) {
        return false;
    }
    s.page = Some(profile.clone());
    s.tiles = None;
    s.over_tiles = false;
    s.edge = None;
    s.edge_since = None;
    s.lanes = Some(lanes);
    s.order = order;
    s.scroll = Some(scroll);
    s.spot = None;
    s.gap = None;
    s.preview = None;
    s.group_preview = None;
    s.hold = None;
    s.into = None;
    s.rest = None;
    s.room = Room::default();
    s.frames = Rc::new(Vec::new());
    s.source = None;
    s.relift = true;
    true
}

type LaneTables = (
    Rc<HashMap<TabId, Option<TabPin>>>,
    Rc<HashMap<TabId, GroupId>>,
    SplitRows,
    FoldedHeads,
);

pub fn row_snapshot(
    rows: Vec<(TabId, f32, f32, f32)>,
    tab: &TabId,
    lanes: &LaneTables,
) -> (Vec<RowFrame>, Option<RowFrame>) {
    let (pins, groups, splits, folded_heads) = lanes;
    let panes: HashSet<&TabId> = splits
        .iter()
        .filter(|(key, _)| split_row_id(key).is_some())
        .flat_map(|(_, s)| s.panes.iter())
        .collect();
    let mut all: Vec<RowFrame> = rows
        .into_iter()
        .filter(|(id, ..)| !panes.contains(id))
        .filter_map(|(id, top, left, width)| {
            let (lead, panes) = match splits.get(&id) {
                Some(split) => (split.panes.first()?.clone(), split.panes.len()),
                None => (id.clone(), 1),
            };
            let pin = pins.get(&lead)?;
            if pin.as_ref().is_some_and(TabPin::is_tile) {
                return None;
            }
            let group_key = folded_group_id(&id);
            let open_group = folded_heads.get(&id).is_some_and(|head| !head.collapsed);
            Some(RowFrame {
                lane: Lane {
                    pinned: matches!(pin, Some(TabPin::Row)),
                    group: folded_heads
                        .get(&id)
                        .and_then(|head| head.parent.clone())
                        .or_else(|| groups.get(&lead).cloned()),
                },
                pinned_section: matches!(pin, Some(TabPin::Row)),
                splits: group_key.is_none(),
                panes,
                open_group,
                tab: id,
                top,
                left,
                width,
            })
        })
        .collect();
    all.sort_by(|a, b| a.top.total_cmp(&b.top));
    let source = all
        .iter()
        .position(|f| &f.tab == tab)
        .map(|i| all.remove(i));
    (all, source)
}

fn lift(window: &str, s: &mut DragState) {
    s.lifted = true;
    let (Some(tab), Some(lanes)) = (s.dragging.clone(), s.lanes.clone()) else {
        return;
    };
    let members = s.group_members.clone();
    let placed = crate::sidebar::list_motion::row_frames(window);
    let block_top = s.group.as_ref().and_then(|g| {
        let key = TabId::from(format!("~group:{}", g.as_str()).as_str());
        placed
            .iter()
            .find(|(id, ..)| *id == key)
            .map(|(_, top, ..)| *top)
    });
    let height = s.group_height;
    let in_block = |id: &TabId| match lanes.2.get(id) {
        Some(split) => split.panes.iter().any(|pane| members.contains(pane)),
        None => members.contains(id),
    };
    let rows: Vec<_> = placed
        .into_iter()
        .filter(|(id, ..)| !in_block(id))
        .filter(|(id, top, ..)| {
            folded_group_id(id).is_none()
                || block_top.is_none_or(|block| *top < block || *top >= block + height)
        })
        .map(|(id, top, left, width)| match block_top {
            Some(block) if top > block => (id, top - height, left, width),
            _ => (id, top, left, width),
        })
        .collect();
    s.group_tops = Rc::new(
        rows.iter()
            .filter_map(|(id, top, ..)| {
                let group = id.as_str().strip_prefix("~group:")?;
                Some((GroupId::new(group), *top))
            })
            .collect(),
    );
    let (mut frames, mut source) = row_snapshot(rows, &tab, &lanes);
    let page = s
        .page
        .as_ref()
        .or(s.home.as_ref())
        .map(|p| p.as_str().to_owned());
    let edge = |which| {
        page.as_deref()
            .and_then(|p| crate::sidebar::list_motion::section_edge(window, p, which))
            .map(|at| match block_top {
                Some(block) if at > block => (at - height).max(block),
                _ => at,
            })
    };
    s.list_top = edge(crate::sidebar::list_motion::SectionEdge::ListTop);
    s.pinned_tail = edge(crate::sidebar::list_motion::SectionEdge::PinnedTail);
    if let Some(list_top) = s.list_top {
        for f in frames.iter_mut().chain(source.as_mut()) {
            f.pinned_section = f.top < list_top;
        }
    }
    if source.is_some() && s.kind == Some(DragKind::Row) {
        s.room.start(RoomKey::Source, Metrics::now().pitch);
    }
    if s.kind == Some(DragKind::Group) {
        s.room.start(RoomKey::Source, s.group_height);
    }
    s.frames = Rc::new(frames);
    s.source = source;
    s.scroll_base = s.scroll_shift_now();
}

impl DragState {
    pub fn scroll_shift_now(&self) -> f32 {
        self.scroll
            .as_ref()
            .map_or(0.0, |h| f32::from(h.offset().y))
    }

    pub fn scrolled(&self) -> f32 {
        self.scroll_shift_now() - self.scroll_base
    }

    fn edge_speed(&self, pointer: Point<Pixels>) -> f32 {
        let Some(handle) = self.scroll.as_ref() else {
            return 0.0;
        };
        let view = handle.bounds();
        if view.size.height <= gpui::px(0.) || !view.contains(&pointer) {
            return 0.0;
        }
        drag_motion::edge_scroll_speed(
            f32::from(pointer.y),
            f32::from(view.origin.y),
            f32::from(view.size.height),
            f32::from(crate::scale::px(drag_motion::SCROLL_EDGE)),
        )
    }
}

fn auto_scroll(window: &str, win: &mut Window, cx: &mut App) {
    let start = with_drag(window, |s| {
        let go = s.lifted && !s.scrolling && s.pointer.is_some_and(|p| s.edge_speed(p) != 0.0);
        if go {
            s.scrolling = true;
        }
        go
    });
    if !start {
        return;
    }
    let key = window.to_owned();
    win.spawn(cx, async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let more = cx
                .update(|window, cx| {
                    let moved = with_drag(&key, |s| {
                        let speed = match (s.dragging.as_ref(), s.pointer) {
                            (Some(_), Some(p)) => s.edge_speed(p),
                            _ => 0.0,
                        };
                        let Some(handle) = s.scroll.clone().filter(|_| speed != 0.0) else {
                            s.scrolling = false;
                            return None;
                        };
                        let offset = handle.offset();
                        let floor = -f32::from(handle.max_offset().y);
                        let next = (f32::from(offset.y) - speed).clamp(floor.min(0.0), 0.0);
                        if (next - f32::from(offset.y)).abs() < f32::EPSILON {
                            s.scrolling = false;
                            return None;
                        }
                        handle.set_offset(point(offset.x, gpui::px(next)));
                        Some(())
                    });
                    if moved.is_some() {
                        retarget(&key, window, cx);
                        window.refresh();
                    }
                    moved.is_some()
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        }
    })
    .detach();
}

pub fn retarget(window: &str, win: &mut Window, cx: &mut App) -> bool {
    let now = crate::sidebar::motion_clock::now();
    let m = Metrics::now();
    let mut hold: Option<Duration> = None;
    let changed = with_drag(window, |s| {
        let Some(pointer) = s.pointer else {
            return false;
        };
        if s.dragging.is_none() {
            return false;
        }
        if !s.lifted {
            let lifted = s.press.is_none_or(|press| {
                let d = pointer - press;
                f32::from(d.x).hypot(f32::from(d.y))
                    > f32::from(crate::scale::px(drag_motion::LIFT_SLOP))
            });
            if !lifted {
                return false;
            }
            if !crate::primitives::virtual_list::painted_all(window) {
                win.refresh();
                return false;
            }
            lift(window, s);
        }
        if s.relift {
            if crate::sidebar::pager::paging(window)
                || !crate::primitives::virtual_list::painted_all(window)
            {
                win.refresh();
                return false;
            }
            s.relift = false;
            lift(window, s);
        }
        let before = (
            s.spot.clone(),
            s.gap.clone(),
            s.preview.as_ref().map(|p| (p.tab.clone(), p.half)),
        );
        let (x, y) = (f32::from(pointer.x), f32::from(pointer.y) - s.scrolled());
        let away = s.over_profile.is_some()
            || s.sidebar_px.is_some_and(|(left, width)| {
                let slop = f32::from(crate::scale::px(drag_motion::AWAY_SLOP));
                x > left + width + slop || x < left - slop
            });
        let over_tiles = !away
            && crate::sidebar::pinned_shown()
            && s.kind != Some(DragKind::Group)
            && !drags_split(s)
            && s.tiles.is_some_and(|b| {
                if s.pin_zone {
                    inside_zone(b, pointer)
                } else {
                    pointer.x >= b.origin.x
                        && pointer.x <= b.right()
                        && over_pins(y, f32::from(b.bottom()) + s.tiles_floor, s.over_tiles)
                }
            });
        let split_over_tiles = !away
            && crate::sidebar::pinned_shown()
            && drags_split(s)
            && split_over_grid(s, pointer, y);
        let collapse = (s.kind == Some(DragKind::Row) && s.source.is_some())
            || s.kind == Some(DragKind::Group);
        let mut armed: Option<(TabId, SplitHalf)> = None;
        if away || s.into.is_some() {
            s.rest = None;
            s.spot = None;
            s.gap = None;
            s.over_tiles = false;
        } else if split_over_tiles {
            s.rest = None;
            s.spot = None;
            s.gap = None;
        } else if over_tiles {
            s.rest = None;
            s.gap = None;
            if s.pin_zone {
                s.spot = Some(DropSpot::Tile(0));
            }
        } else {
            if s.over_tiles {
                s.over_tiles = false;
                if matches!(s.spot, Some(DropSpot::Tile(_) | DropSpot::Folder(..))) {
                    s.spot = None;
                }
            }
            let frames = s.frames.clone();
            let source = s.source.clone();
            let capsule = s.pane.clone().and_then(|pane| {
                let f = frames.iter().find(|f| f.tab == pane.split)?;
                let top = drag_motion::shown_top(f, &frames, source.as_ref(), s.gap.as_ref(), m);
                let slop = if matches!(s.spot, Some(DropSpot::Pane(..))) {
                    f32::from(crate::scale::px(PANE_ZONE_SLOP))
                } else {
                    0.0
                };
                let inside = x >= f.left
                    && x <= f.left + f.width
                    && y >= top - slop
                    && y <= top + m.height + slop;
                inside.then(|| DropSpot::Pane(pane.split.clone(), pane.index_at(x - f.left)))
            });
            let home_page = s.page.as_ref().is_none_or(|p| Some(p) == s.home.as_ref());
            let lone_top_app = s.kind == Some(DragKind::Tile) && s.folder.is_none();
            let holds = (s.kind == Some(DragKind::Row) || lone_top_app)
                && s.edge.is_none()
                && capsule.is_none()
                && ((lone_top_app && home_page)
                    || source.as_ref().is_some_and(|f| f.splits)
                    || (s.pane.is_some() && home_page));
            let split_ready = s.moving.len() < 2 && !drags_split(s);
            let splits = holds && (s.hold_groups || split_ready);
            let two_stage = s.hold_groups && split_ready;
            let moving = s.moving.clone();
            let offered = splits
                .then(|| split_hit(&frames, source.as_ref(), s.gap.as_ref(), point(x, y), m))
                .flatten()
                .filter(|(target, _)| !moving.contains(target))
                .or_else(|| {
                    let rest = s
                        .rest
                        .as_ref()
                        .filter(|r| (r.armed || two_stage) && splits)?;
                    let f = frames.iter().find(|f| f.tab == rest.target)?;
                    let top =
                        drag_motion::shown_top(f, &frames, source.as_ref(), s.gap.as_ref(), m);
                    let inside = x >= f.left
                        && x <= f.left + f.width
                        && y > top + m.height * HELD_BAND
                        && y < top + m.height * (1.0 - HELD_BAND);
                    let half = if x < f.left + f.width / 2.0 {
                        SplitHalf::Left
                    } else {
                        SplitHalf::Right
                    };
                    inside.then(|| (rest.target.clone(), half))
                });
            let mut waiting = None;
            let in_capsule = capsule.is_some();
            if let Some(spot) = capsule {
                s.rest = None;
                s.gap = None;
                s.spot = Some(spot);
            }
            match offered {
                Some((target, half)) if two_stage => {
                    let now = crate::sidebar::motion_clock::now();
                    if !s.rest.as_ref().is_some_and(|rest| rest.target == target) {
                        s.rest = Some(SplitRest {
                            target: target.clone(),
                            at: pointer,
                            since: now,
                            armed: false,
                            split: false,
                            due: None,
                        });
                    }
                    if let Some(rest) = s.rest.as_mut() {
                        let (armed_now, next) = two_stage_hold(rest, now);
                        hold = next;
                        if armed_now {
                            armed = Some((target, half));
                        } else {
                            waiting = Some(target);
                        }
                    }
                }
                Some((target, half)) => {
                    let (ready, started) = match &s.rest {
                        Some(rest) if rest.target == target => {
                            let d = pointer - rest.at;
                            let still = f32::from(d.x).hypot(f32::from(d.y))
                                <= f32::from(crate::scale::px(SPLIT_REST_SLOP));
                            let ready = rest.armed
                                || (still
                                    && crate::sidebar::motion_clock::since(rest.since)
                                        >= Duration::from_millis(SPLIT_HOLD_MS));
                            if ready || still {
                                (ready, false)
                            } else {
                                (false, true)
                            }
                        }
                        _ => (false, true),
                    };
                    if started {
                        let now = crate::sidebar::motion_clock::now();
                        s.rest = Some(SplitRest {
                            target: target.clone(),
                            at: pointer,
                            since: now,
                            armed: false,
                            split: false,
                            due: None,
                        });
                        hold = Some(Duration::from_millis(SPLIT_HOLD_MS + 5));
                    }
                    if ready {
                        if let Some(rest) = s.rest.as_mut() {
                            rest.armed = true;
                        }
                        armed = Some((target, half));
                    } else {
                        waiting = Some(target);
                    }
                }
                None => s.rest = None,
            }
            if let Some((target, half)) = armed.as_ref().filter(|_| !in_capsule) {
                s.spot = Some(
                    if s.hold_groups && !s.rest.as_ref().is_some_and(|r| r.split) {
                        DropSpot::Group(target.clone())
                    } else {
                        DropSpot::Split(target.clone(), *half)
                    },
                );
            } else if !in_capsule
                && !waiting.as_ref().is_some_and(|w| {
                    !matches!(s.spot, Some(DropSpot::Split(..) | DropSpot::Group(_)))
                        && gap_beside(&frames, s.gap.as_ref(), w)
                })
            {
                let spot = match s.list_top {
                    Some(list_top) => {
                        let pinned = if s.kind == Some(DragKind::Group) {
                            y < list_top
                        } else {
                            over_pins(y, list_top, pins_a_row(&frames, s.spot.as_ref()))
                        };
                        aim_section(
                            &frames,
                            source.as_ref(),
                            s.gap.as_ref(),
                            y,
                            m,
                            pinned,
                            pinned.then_some(list_top - PIN_ZONE_HYSTERESIS),
                        )
                    }
                    None => aim_rows(&frames, source.as_ref(), s.gap.as_ref(), y, m),
                };
                s.gap = Some(spot.clone());
                s.spot = Some(spot);
            }
        }
        s.over_tiles = over_tiles;
        let edge_dropped = disarm_edge_over_tiles(s);
        let pin_gap_to = if over_tiles && s.pin_zone {
            pin_slot_pitch()
        } else {
            0.0
        };
        let pin_gap_moved = s
            .pin_gap
            .get_or_insert_with(|| drag_motion::Slide::resting(0.0, drag_motion::ROOM_OMEGA))
            .aim(pin_gap_to, now);
        let full = |target: &TabId| {
            s.lanes
                .as_ref()
                .and_then(|lanes| lanes.2.get(target))
                .is_some_and(SplitRow::full)
        };
        let groups = s.hold_groups && !s.rest.as_ref().is_some_and(|r| r.split);
        let previewed = armed.as_ref().filter(|(t, _)| !groups && !full(t));
        aim_preview(&mut s.preview, previewed.map(|(t, h)| (t, *h)), now);
        let grouped = armed.as_ref().filter(|_| groups);
        aim_preview(&mut s.group_preview, grouped.map(|(t, h)| (t, *h)), now);
        let panes_moved = aim_pane_slots(s, now);
        let insertion_gap = s.gap.as_ref().filter(|gap| {
            **gap != DropSpot::RowsEnd
                || !matches!(s.spot, Some(DropSpot::Split(..) | DropSpot::Group(_)))
        });
        let targets = room_targets(insertion_gap, collapse, m);
        let moved = s.room.aim(&targets, now);
        let after = (
            s.spot.clone(),
            s.gap.clone(),
            s.preview.as_ref().map(|p| (p.tab.clone(), p.half)),
        );
        moved || pin_gap_moved || panes_moved || edge_dropped || before != after
    });
    note_drop_aim(window);
    if let Some(after) = hold {
        drag_motion::retarget_later(window, after, win, cx);
    }
    changed
}

fn two_stage_hold(rest: &mut SplitRest, now: Instant) -> (bool, Option<Duration>) {
    let arm = Duration::from_millis(SPLIT_HOLD_MS);
    let split = Duration::from_millis(SPLIT_STAGE_MS);
    let over = now.saturating_duration_since(rest.since);
    if over >= arm && !rest.armed {
        rest.armed = true;
        ardia_telemetry::counts::count("tab_hold_group_previews");
    }
    if over >= split && !rest.split {
        rest.split = true;
        ardia_telemetry::counts::count("tab_hold_split_previews");
    }
    let threshold = if over < arm { arm } else { split };
    let pending = rest.due.is_some_and(|due| now < due);
    let next = (over < split && !pending).then(|| threshold - over + Duration::from_millis(5));
    if let Some(after) = next {
        rest.due = Some(now + after);
    }
    (rest.armed, next)
}

pub fn point_moved(window: &str, pointer: Point<Pixels>, win: &mut Window, cx: &mut App) {
    let fresh = with_drag(window, |s| {
        let fresh = s.pointer != Some(pointer);
        s.pointer = Some(pointer);
        fresh
    });
    if fresh && retarget(window, win, cx) {
        win.refresh();
    }
    if fresh {
        auto_scroll(window, win, cx);
    }
}

pub fn row_spot(
    bounds: Bounds<Pixels>,
    gap_above: bool,
    pointer: Point<Pixels>,
    tab: &TabId,
) -> DropSpot {
    let pitch = px(sidebar::row_pitch());
    let top = if gap_above {
        bounds.origin.y + pitch
    } else {
        bounds.origin.y
    };
    let center = top + px(sidebar::row_height()) / 2.0;
    if pointer.y < center {
        DropSpot::BeforeRow(tab.clone())
    } else {
        DropSpot::AfterRow(tab.clone())
    }
}

pub fn in_split_band(row_top: Pixels, pointer: Point<Pixels>) -> bool {
    let height = px(sidebar::row_height());
    pointer.y > row_top + height * 0.25 && pointer.y < row_top + height * 0.75
}

fn split_over_grid(s: &DragState, pointer: Point<Pixels>, y: f32) -> bool {
    s.tiles.is_some_and(|b| {
        if s.pin_zone {
            inside_zone(b, pointer)
        } else {
            pointer.x >= b.origin.x
                && pointer.x <= b.right()
                && over_pins(y, f32::from(b.bottom()) + s.tiles_floor, false)
        }
    })
}

pub fn inside_zone(zone: Bounds<Pixels>, pointer: Point<Pixels>) -> bool {
    let slop = crate::scale::px(PIN_ZONE_SLOP);
    pointer.x >= zone.origin.x - slop
        && pointer.x <= zone.right() + slop
        && pointer.y >= zone.origin.y - slop
        && pointer.y <= zone.bottom() + slop
}

pub fn over_pins(y: f32, list_top: f32, was_over: bool) -> bool {
    y < list_top
        + if was_over {
            PIN_ZONE_HYSTERESIS
        } else {
            -PIN_ZONE_HYSTERESIS
        }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeZone {
    pub left: f32,
    pub width: f32,
    pub window_width: f32,
    pub scale: f32,
}

pub fn edge_at(zone: EdgeZone, x: f32, armed: Option<Edge>) -> Option<Edge> {
    let band = EDGE_BAND * zone.scale;
    if zone.width < band * 3.0 {
        return None;
    }
    let right = zone.left + zone.width;
    let grow = |edge: Edge| {
        if armed == Some(edge) {
            EDGE_SLOP * zone.scale
        } else {
            0.0
        }
    };
    let reach = EDGE_REACH * zone.scale;
    let left_rim = if zone.left <= reach { 0.0 } else { zone.left };
    let right_rim = if right >= zone.window_width - reach {
        zone.window_width
    } else {
        right
    };
    let left_inner = zone.left + band + grow(Edge::Left);
    let left_outer = left_rim - reach - grow(Edge::Left);
    let right_inner = right - band - grow(Edge::Right);
    let right_outer = right_rim + reach + grow(Edge::Right);
    if x >= left_outer && x < left_inner {
        Some(Edge::Left)
    } else if x > right_inner && x <= right_outer {
        Some(Edge::Right)
    } else {
        None
    }
}

fn note_drop_aim(window: &str) {
    let aim = with_drag(window, |s| {
        s.lifted.then(|| match (&s.spot, &s.into) {
            (_, Some(group)) => Some(format!("into:{group:?}")),
            (Some(spot), None) => Some(format!("{spot:?}")),
            (None, None) => None,
        })
    });
    if let Some(aim) = aim {
        crate::primitives::haptics::note_aim(&format!("sidebar:{window}"), aim);
    }
}

fn set_spot(window: &str, spot: Option<DropSpot>, over_tiles: bool, win: &mut Window) {
    let changed = with_drag(window, |s| {
        let changed = s.spot != spot || s.over_tiles != over_tiles;
        s.spot = spot;
        s.over_tiles = over_tiles;
        disarm_edge_over_tiles(s) || changed
    });
    note_drop_aim(window);
    if changed {
        win.refresh();
    }
}

fn edge_may_hop(s: &DragState) -> bool {
    s.dragging.is_some() && s.lifted && !s.over_tiles && s.over_profile.is_none() && !drags_split(s)
}

fn disarm_edge_over_tiles(s: &mut DragState) -> bool {
    if !s.over_tiles || s.edge.is_none() {
        return false;
    }
    s.edge = None;
    s.edge_since = None;
    true
}

pub(crate) fn aim_edge(
    c_window: &str,
    emit: &Emit,
    sidebar: Option<(f32, f32)>,
    pointer: Point<Pixels>,
    win: &mut Window,
    cx: &mut App,
) {
    let Some((x, w)) = sidebar else {
        return;
    };
    let scale = crate::scale::current();
    let zone = EdgeZone {
        left: x * scale,
        width: w * scale,
        window_width: f32::from(win.viewport_size().width),
        scale,
    };
    let pointer_x = f32::from(pointer.x);
    let start = with_drag(c_window, |s| {
        let edge = edge_at(zone, pointer_x, s.edge).filter(|_| edge_may_hop(s));
        if edge.is_none() {
            s.edge_spent = false;
        }
        let edge = edge.filter(|_| !s.edge_spent);
        if s.edge == edge {
            return None;
        }
        s.edge = edge;
        if edge.is_some() {
            s.rest = None;
        }
        s.edge_since = edge.map(|_| crate::sidebar::motion_clock::now());
        Some(edge)
    });
    let Some(edge) = start else {
        return;
    };
    win.refresh();
    let Some(edge) = edge else {
        return;
    };
    let key = c_window.to_owned();
    let emit = emit.clone();
    win.spawn(cx, async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(EDGE_HOLD_MS))
            .await;
        let _ = cx.update(|window, cx| {
            let fire = with_drag(&key, |s| {
                let held = s.edge == Some(edge)
                    && edge_may_hop(s)
                    && s.edge_since.is_some_and(|t| {
                        crate::sidebar::motion_clock::since(t)
                            >= Duration::from_millis(EDGE_HOLD_MS)
                    });
                if held {
                    s.edge = None;
                    s.edge_since = None;
                    s.edge_spent = true;
                    s.profile_hop = Some(ProfileHop::Edge);
                }
                held
            });
            if fire {
                emit.send(
                    Msg::command(match edge {
                        Edge::Left => "previousProfile",
                        Edge::Right => "nextProfile",
                    }),
                    window,
                    cx,
                );
                window.refresh();
            }
        });
    })
    .detach();
}

#[derive(Clone)]
pub struct RowTarget {
    pub window: String,
    pub emit: Emit,
    pub tab: TabId,
    pub sidebar: Option<(f32, f32)>,
    pub splits: bool,
}

impl RowTarget {
    pub fn new(c: &Chrome, tab: &Tab) -> Self {
        RowTarget {
            window: c.window.id.as_str().to_owned(),
            emit: c.emit.clone(),
            tab: tab.id.clone(),
            sidebar: c.layout.shown_sidebar().map(|r| (r.x, r.w)),
            splits: tab.pin.is_none() && c.state.split_of(tab.id.as_str()).is_none(),
        }
    }

    pub fn split_row(c: &Chrome, key: &TabId) -> Self {
        RowTarget {
            window: c.window.id.as_str().to_owned(),
            emit: c.emit.clone(),
            tab: key.clone(),
            sidebar: c.layout.shown_sidebar().map(|r| (r.x, r.w)),
            splits: false,
        }
    }

    pub fn moved(&self, event: &DragMoveEvent<TabDrag>, win: &mut Window, cx: &mut App) {
        let pointer = event.event.position;
        note_sidebar(&self.window, self.sidebar);
        point_moved(&self.window, pointer, win, cx);
        aim_edge(&self.window, &self.emit, self.sidebar, pointer, win, cx);
    }
}

pub fn note_sidebar(window: &str, sidebar: Option<(f32, f32)>) {
    let Some((x, w)) = sidebar else {
        return;
    };
    let scale = crate::scale::current();
    with_drag(window, |s| s.sidebar_px = Some((x * scale, w * scale)));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incoming {
    Before(TabId),
    End,
}

pub fn incoming_before(rows: &[(TabId, f32)], y: f32, row_height: f32) -> Incoming {
    rows.iter()
        .find(|(_, top)| top + row_height / 2.0 > y)
        .map_or(Incoming::End, |(id, _)| Incoming::Before(id.clone()))
}

pub fn incoming(c: &Chrome) -> Option<Incoming> {
    let state = c.host.store().snapshot();
    let (_, y) = crate::sidebar::strip_drag::incoming(&c.window.id, &state.focus_order)?;
    let drops = DropContext::new(c);
    let window = c.window.id.as_str();
    let rows: Vec<(TabId, f32)> = drops
        .order
        .iter()
        .filter(|id| !matches!(drops.pins.get(*id), Some(Some(pin)) if pin.is_tile()))
        .filter_map(|id| {
            crate::sidebar::list_motion::row_top(window, id)
                .map(|top| (id.clone(), crate::scale::points(Pixels::from(top))))
        })
        .collect();
    let spot = incoming_before(&rows, y, sidebar::row_height());
    let index = match &spot {
        Incoming::Before(id) => c.window.tab_ids.iter().position(|t| t == id),
        Incoming::End => None,
    };
    crate::sidebar::strip_drag::set_insert(&c.window.id, index);
    Some(spot)
}

pub fn note_window_bounds(c: &Chrome) -> AnyElement {
    let window = c.window.id.clone();
    let order = c.state.focus_order.clone();
    gpui::canvas(
        move |_, w, _| {
            let b = w.bounds();
            crate::sidebar::strip_drag::note_window_order(order.clone());
            crate::sidebar::strip_drag::note_bounds(
                &window,
                crate::sidebar::strip_drag::ScreenRect {
                    x: crate::scale::points(b.origin.x),
                    y: crate::scale::points(b.origin.y),
                    w: crate::scale::points(b.size.width),
                    h: crate::scale::points(b.size.height),
                },
            );
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
    .into_any_element()
}

pub fn note_cross_move(
    window: &ardia_state::WindowId,
    event: &DragMoveEvent<TabDrag>,
    win: &mut Window,
    cx: &mut App,
) {
    if split_row_id(&event.drag(cx).tab).is_some() {
        return;
    }
    let b = win.bounds();
    let at = (
        crate::scale::points(b.origin.x + event.event.position.x),
        crate::scale::points(b.origin.y + event.event.position.y),
    );
    let tab = event.drag(cx).tab.clone();
    if crate::sidebar::strip_drag::moved(window, &tab, at) {
        cx.refresh_windows();
    }
}

pub fn land_cross(
    window: &ardia_state::WindowId,
    store: &ardia_state::BrowserStore,
    emit: &Emit,
    win: &mut Window,
    cx: &mut App,
) {
    let moving = with_drag(window.as_str(), |s| s.moving.clone());
    let msg = match crate::sidebar::strip_drag::release(window, &store.snapshot().focus_order) {
        Some(crate::sidebar::strip_drag::Release::Across(landing)) => {
            let tabs = carried(&moving, &landing.tab);
            let last = tabs.last().cloned().unwrap_or_else(|| landing.tab.clone());
            let index = landing.index.unwrap_or(usize::MAX);
            let mut actions: Vec<Action> = tabs
                .into_iter()
                .enumerate()
                .map(|(i, tab)| Action::MoveTab {
                    tab,
                    window: landing.window.clone(),
                    index: index.saturating_add(i),
                })
                .collect();
            actions.push(Action::ActivateTab { tab: last });
            Msg::Stores(actions)
        }
        Some(crate::sidebar::strip_drag::Release::Outside { tab, at }) => Msg::TearOff {
            tabs: carried(&moving, &tab),
            at,
        },
        None => return,
    };
    end(window.as_str());
    emit.send(msg, win, cx);
    cx.refresh_windows();
}

fn carried(moving: &[TabId], tab: &TabId) -> Vec<TabId> {
    if moving.len() > 1 && moving.contains(tab) {
        moving.to_vec()
    } else {
        vec![tab.clone()]
    }
}

pub const MAX_DROPPED_TABS: usize = 50;

pub fn dropped_file_urls(paths: &[std::path::PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|p| crate::window::page_overlays::file_url(p))
        .take(MAX_DROPPED_TABS)
        .collect()
}

fn is_web_drop(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.and_then(|r| r.chars().next())
        .is_some_and(|c| c != '/' && !c.is_whitespace())
}

pub fn dropped_item_urls(items: &gpui::ExternalItems) -> Vec<String> {
    let files = dropped_file_urls(items.paths());
    let links = items
        .urls()
        .iter()
        .map(|url| url.trim().to_owned())
        .filter(|url| is_web_drop(url));
    let text = items.text().map(str::trim).and_then(|raw| {
        if raw.chars().any(char::is_whitespace) {
            None
        } else {
            ardia_state::omnibox::url::fixup_url(raw).filter(|url| is_web_drop(url))
        }
    });
    files
        .into_iter()
        .chain(links)
        .chain(text)
        .take(MAX_DROPPED_TABS)
        .collect()
}

pub fn items_drop(
    window: &ardia_state::WindowId,
    index: Option<usize>,
    items: &gpui::ExternalItems,
) -> Option<Msg> {
    urls_drop(window, index, dropped_item_urls(items))
}

fn urls_drop(
    window: &ardia_state::WindowId,
    index: Option<usize>,
    urls: Vec<String>,
) -> Option<Msg> {
    if urls.is_empty() {
        return None;
    }
    Some(Msg::Stores(
        urls.into_iter()
            .enumerate()
            .map(|(i, url)| Action::NewTab {
                window: window.clone(),
                tab: ardia_state::NewTab {
                    url: Some(url),
                    background: i > 0,
                    index: index.map(|at| at + i),
                    ..ardia_state::NewTab::default()
                },
            })
            .collect(),
    ))
}

pub fn file_drop(
    window: &ardia_state::WindowId,
    index: Option<usize>,
    paths: &gpui::ExternalPaths,
) -> Option<Msg> {
    urls_drop(window, index, dropped_file_urls(paths.paths()))
}

pub fn carried_tabs(window: &str, tab: &TabId) -> Vec<TabId> {
    with_drag(window, |s| {
        if !s.moving.is_empty() && (split_row_id(tab).is_some() || s.moving.contains(tab)) {
            s.moving.to_vec()
        } else {
            vec![tab.clone()]
        }
    })
}

pub fn row_gaps(c: &Chrome, tab: &TabId) -> (bool, bool) {
    if let Some(Incoming::Before(id)) = incoming(c) {
        return (&id == tab, false);
    }
    with_drag(c.window.id.as_str(), |s| match &s.spot {
        _ if !s.live() => (false, false),
        Some(DropSpot::BeforeRow(t)) => (t == tab, false),
        Some(DropSpot::AfterRow(t)) => (false, t == tab),
        _ => (false, false),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewLook {
    pub half: SplitHalf,
    pub shown: f32,
    pub to_left: f32,
    pub width: Option<f32>,
    pub moving: bool,
}

pub fn split_half(c: &Chrome, tab: &TabId) -> Option<PreviewLook> {
    let now = crate::sidebar::motion_clock::now();
    with_drag(c.window.id.as_str(), |s| {
        let p = s.preview.as_ref().filter(|p| &p.tab == tab)?;
        let shown = p.shown.value(now);
        let moving = p.shown.moving(now) || p.to_left.moving(now);
        (shown > 0.0 || moving).then(|| PreviewLook {
            half: p.half,
            shown,
            to_left: p.to_left.value(now),
            width: s.frames.iter().find(|f| &f.tab == tab).map(|f| f.width),
            moving,
        })
    })
}

fn full_split(window: &str, key: &TabId) -> bool {
    with_drag(window, |s| {
        s.lanes
            .as_ref()
            .and_then(|lanes| lanes.2.get(key))
            .is_some_and(SplitRow::full)
    })
}

pub fn full_split_half(c: &Chrome, key: &TabId) -> Option<SplitHalf> {
    with_drag(c.window.id.as_str(), |s| match &s.spot {
        Some(DropSpot::Split(target, half))
            if target == key
                && s.lanes
                    .as_ref()
                    .and_then(|lanes| lanes.2.get(key))
                    .is_some_and(SplitRow::full) =>
        {
            Some(*half)
        }
        _ => None,
    })
}

pub fn gap_of(height: f32) -> AnyElement {
    div().flex_none().h(Pixels::from(height)).into_any_element()
}

pub fn split_halves(half: SplitHalf, fill: Hsla) -> AnyElement {
    let radius = row_look::chrome_radius();
    div()
        .absolute()
        .inset_0()
        .flex()
        .gap(px(SPLIT_GAP))
        .child(
            div()
                .flex_1()
                .rounded(px(radius))
                .when(half == SplitHalf::Left, |d| d.bg(fill)),
        )
        .child(
            div()
                .flex_1()
                .rounded(px(radius))
                .when(half == SplitHalf::Right, |d| d.bg(fill)),
        )
        .into_any_element()
}

#[derive(Clone)]
pub struct DropContext {
    pub window: String,
    pub emit: Emit,
    pub pins: Rc<HashMap<TabId, Option<TabPin>>>,
    pub groups: Rc<HashMap<TabId, GroupId>>,
    pub tiles: Rc<Vec<TabId>>,
    pub order: Rc<Vec<TabId>>,
    pub profile: ardia_state::ProfileId,
    pub current: bool,
    pub selection: Rc<Vec<TabId>>,
    pub splits: SplitRows,
    pub hold_groups: bool,
    pub folded: FoldedHeads,
}

type TablesKey = (usize, usize, usize, usize, String, u64);

pub fn page_of(
    page: Option<&ardia_state::ProfileId>,
    window: &ardia_state::ProfileId,
) -> (ardia_state::ProfileId, bool) {
    match page {
        Some(page) => (page.clone(), page == window),
        None => (window.clone(), true),
    }
}

type DropTables = (
    Rc<HashMap<TabId, Option<TabPin>>>,
    Rc<HashMap<TabId, GroupId>>,
    Rc<Vec<TabId>>,
    Rc<Vec<TabId>>,
    SplitRows,
    FoldedHeads,
);

thread_local! {
    static DROP_TABLES: RefCell<Option<(TablesKey, DropTables)>> = const { RefCell::new(None) };
    static OTHER_PAGE_TABLES: RefCell<Vec<(TablesKey, DropTables)>> = const { RefCell::new(Vec::new()) };
}

const OTHER_PAGES_KEPT: usize = 4;

thread_local! {
    static TABLE_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn drop_table_builds() -> u64 {
    TABLE_BUILDS.with(std::cell::Cell::get)
}

fn other_page_tables(key: &TablesKey, build: impl FnOnce() -> DropTables) -> DropTables {
    if let Some(found) = OTHER_PAGE_TABLES.with(|cell| {
        cell.borrow()
            .iter()
            .find(|(cached, _)| cached == key)
            .map(|(_, tables)| tables.clone())
    }) {
        return found;
    }
    let tables = build();
    OTHER_PAGE_TABLES.with(|cell| {
        let mut cached = cell.borrow_mut();
        cached.retain(|(old, _)| old.4 != key.4 || old.5 != key.5);
        cached.push((key.clone(), tables.clone()));
        let over = cached.len().saturating_sub(OTHER_PAGES_KEPT);
        cached.drain(..over);
    });
    tables
}

impl DropContext {
    pub fn first_row(&self) -> Option<&TabId> {
        self.order
            .iter()
            .find(|id| !matches!(self.pins.get(*id), Some(Some(pin)) if pin.is_tile()))
    }

    pub fn new(c: &Chrome) -> Self {
        let key: TablesKey = (
            Arc::as_ptr(&c.state.tabs) as usize,
            Arc::as_ptr(&c.state.groups) as usize,
            Arc::as_ptr(&c.state.windows) as usize,
            Arc::as_ptr(&c.state.splits) as usize,
            c.window.id.as_str().to_owned(),
            c.sections.generation,
        );
        let (profile, current) = page_of(c.sections.profile.as_ref(), &c.window.profile_id);
        let cached = DROP_TABLES.with(|cell| {
            cell.borrow()
                .as_ref()
                .filter(|(cached, _)| *cached == key)
                .map(|(_, tables)| tables.clone())
        });
        let (pins, groups, tiles, order, splits, folded) = match cached {
            Some(tables) => tables,
            None if !current => other_page_tables(&key, || Self::tables(c)),
            None => {
                let tables = Self::tables(c);
                let previous = DROP_TABLES.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .filter(|(old, _)| old.4 == key.4)
                        .map(|(_, old)| (old.1.clone(), old.3.clone()))
                });
                if let Some((groups_before, before)) = previous {
                    if crate::sidebar::list_motion::order_changed(
                        (before.as_slice(), &*groups_before),
                        (tables.3.as_slice(), &*tables.1),
                    ) {
                        crate::sidebar::list_motion::note_list_change(c.window.id.as_str());
                    }
                    let closed =
                        crate::sidebar::list_motion::closed_rows(&before, &tables.3, |id| {
                            c.state.tab(id.as_str()).is_some()
                        });
                    crate::sidebar::list_motion::note_closes(c.window.id.as_str(), &closed);
                    let jumped = if drag_motion::busy(c.window.id.as_str()) {
                        Vec::new()
                    } else {
                        crate::sidebar::list_motion::jumped_rows(&before, &tables.3)
                    };
                    crate::sidebar::list_motion::note_jumps(c.window.id.as_str(), &jumped);
                    let opened = crate::sidebar::list_motion::opened_rows(&before, &tables.3);
                    crate::sidebar::list_motion::note_opens(
                        c.window.id.as_str(),
                        &opened,
                        &tables.3,
                    );
                }
                drag_motion::note_order(
                    &key.4,
                    &tables.3,
                    &DropLanes {
                        order: tables.3.clone(),
                        pins: tables.0.clone(),
                        groups: tables.1.clone(),
                        splits: tables.4.clone(),
                        folded: tables.5.clone(),
                    },
                );
                DROP_TABLES.with(|cell| *cell.borrow_mut() = Some((key, tables.clone())));
                tables
            }
        };
        if current {
            let window = c.window.id.as_str();
            let followed = with_drag(window, |s| {
                follow_page(
                    s,
                    &profile,
                    (pins.clone(), groups.clone(), splits.clone(), folded.clone()),
                    order.clone(),
                    crate::sidebar::scroll_edge::handle(&format!("{window}:{profile}")),
                )
            });
            if followed {
                crate::primitives::haptics::forget_aim(&format!("sidebar:{window}"));
            }
        }
        DropContext {
            window: c.window.id.as_str().to_owned(),
            emit: c.emit.clone(),
            pins,
            groups,
            tiles,
            order,
            profile,
            current,
            selection: Rc::new(c.window.chrome.selection.clone()),
            splits,
            hold_groups: c.state.settings.tab_hold == ardia_state::settings::TabHold::Group,
            folded,
        }
    }

    pub fn into_group(&self, carried: Vec<TabId>, group: &ardia_state::GroupId) -> Vec<Msg> {
        if carried
            .first()
            .is_some_and(|lead| !self.pins.contains_key(lead))
        {
            return vec![Msg::Store(Action::DropTabsInProfile {
                tabs: carried,
                profile: self.profile.clone(),
                before: None,
                lane: ardia_state::actions::ProfileLane::List(Some(group.clone())),
            })];
        }
        carried
            .into_iter()
            .map(|tab| Msg::DropTab {
                tab,
                before: None,
                group: Some(group.clone()),
                pin: None,
            })
            .collect()
    }

    pub fn moving_with(&self, tab: &TabId) -> Vec<TabId> {
        if let Some(split) = self.splits.get(tab).filter(|_| split_row_id(tab).is_some()) {
            return split.panes.clone();
        }
        if self.selection.len() < 2 || !self.selection.contains(tab) {
            return Vec::new();
        }
        self.order
            .iter()
            .filter(|id| self.selection.contains(id))
            .cloned()
            .collect()
    }

    fn tables(c: &Chrome) -> DropTables {
        TABLE_BUILDS.with(|builds| builds.set(builds.get() + 1));
        Self::tables_for(c.state, c.sections)
    }

    pub(crate) fn tables_for(
        state: &ardia_state::BrowserState,
        sections: &crate::sidebar::model::Sections,
    ) -> DropTables {
        let mut pins = HashMap::new();
        let mut groups = HashMap::new();
        let mut splits = HashMap::new();
        let mut folded = HashMap::new();
        let order = sections.ordered_tabs();
        for id in &order {
            if let Some(tab) = state.tab(id.as_str()) {
                pins.insert(id.clone(), tab.pin.clone());
            }
            if let Some(inner) = ardia_state::groups::innermost_group_of(&state.groups, id.as_str())
            {
                let mut chain = ardia_state::groups::ancestors(&state.groups, inner.as_str());
                chain.reverse();
                chain.push(inner);
                for (at, group) in chain.iter().enumerate() {
                    let key = drag_motion::group_row_key(group);
                    match folded.get_mut(&key) {
                        Some(FoldedHead { last, .. }) => *last = id.clone(),
                        None => {
                            let parent = at.checked_sub(1).map(|p| chain[p].clone());
                            let info = state.groups.get(group);
                            let pinned = info.is_some_and(|g| g.pinned);
                            let collapsed = info.is_some_and(|g| g.collapsed);
                            let pin = (pinned && parent.is_none()).then_some(TabPin::Row);
                            pins.insert(key.clone(), pin);
                            let members: Rc<[TabId]> = match info {
                                Some(g) if !g.tab_ids.is_empty() => Rc::from(g.tab_ids.as_slice()),
                                _ => Rc::from([id.clone()]),
                            };
                            folded.insert(
                                key,
                                FoldedHead {
                                    first: id.clone(),
                                    members,
                                    last: id.clone(),
                                    parent,
                                    collapsed,
                                },
                            );
                        }
                    }
                }
            }
            if let Some(group) = state.group_of(id.as_str()) {
                groups.insert(id.clone(), group.id.clone());
            }
            if let Some(split) = state.split_of(id.as_str()) {
                let panes = ardia_state::tidy::split_row_panes(state, id);
                let stacked = split.orientation == Orientation::Vertical;
                if panes.contains(id) {
                    splits
                        .entry(split_row_key(split.id.as_str()))
                        .or_insert_with(|| SplitRow {
                            panes,
                            size: split.pane_count(),
                            stacked,
                        });
                } else if split.pane_count() >= ardia_state::splits::MAX_SPLIT_PANES {
                    splits.insert(
                        id.clone(),
                        SplitRow {
                            panes: vec![id.clone()],
                            size: split.pane_count(),
                            stacked,
                        },
                    );
                }
            }
        }
        (
            Rc::new(pins),
            Rc::new(groups),
            Rc::new(
                crate::sidebar::folders::tile_cells(&sections.tiles)
                    .iter()
                    .filter_map(|cell| crate::sidebar::pinned_grid::cell_head(cell).cloned())
                    .collect(),
            ),
            Rc::new(order),
            Rc::new(splits),
            Rc::new(folded),
        )
    }

    pub fn dragged_tabs(&self, tab: &TabId, state: &DragState) -> Vec<TabId> {
        if split_row_id(tab).is_some() || (state.moving.len() > 1 && state.moving.contains(tab)) {
            return state.moving.to_vec();
        }
        vec![tab.clone()]
    }

    pub fn row_spot(&self, spot: DropSpot) -> DropSpot {
        let panes = |key: &TabId| self.splits.get(key).map(|split| &split.panes);
        match spot {
            DropSpot::BeforeRow(key) => match panes(&key).and_then(|p| p.first()) {
                Some(first) => DropSpot::BeforeRow(first.clone()),
                None => DropSpot::BeforeRow(key),
            },
            DropSpot::AfterRow(key) => match panes(&key).and_then(|p| p.last()) {
                Some(last) => DropSpot::AfterRow(last.clone()),
                None => DropSpot::AfterRow(key),
            },
            spot => spot,
        }
    }

    fn split_drop(&self, tab: &TabId, target: &TabId, half: SplitHalf) -> Vec<Msg> {
        let Some(split) = self.splits.get(target) else {
            let side = match half {
                SplitHalf::Left => ardia_state::splits::SplitSide::Left,
                SplitHalf::Right => ardia_state::splits::SplitSide::Right,
            };
            return vec![Msg::Store(Action::DropIntoSplit {
                tab: tab.clone(),
                anchor: target.clone(),
                side,
            })];
        };
        if split.full() {
            return vec![Msg::Store(crate::content::split_view::maxed_out_toast(
                &ardia_state::WindowId::from(self.window.as_str()),
            ))];
        }
        let anchor = match half {
            SplitHalf::Left => split.panes.first(),
            SplitHalf::Right => split.panes.last(),
        };
        let Some(anchor) = anchor.cloned() else {
            return Vec::new();
        };
        let side = match (half, split.stacked) {
            (SplitHalf::Left, false) => ardia_state::splits::SplitSide::Left,
            (SplitHalf::Right, false) => ardia_state::splits::SplitSide::Right,
            (SplitHalf::Left, true) => ardia_state::splits::SplitSide::Top,
            (SplitHalf::Right, true) => ardia_state::splits::SplitSide::Bottom,
        };
        vec![Msg::Store(Action::DropIntoSplit {
            tab: tab.clone(),
            anchor,
            side,
        })]
    }

    pub fn drop(&self, drag: &TabDrag, win: &mut Window, cx: &mut App) {
        let state = with_drag(&self.window, |s| s.clone());
        if state.dragging.is_none() || !self.current {
            return;
        }
        end(&self.window);
        crate::press_telemetry::note_drag_ended(
            self.drop_kind(drag.dragged(), &state),
            state.spot.is_some(),
            state.lifted,
        );
        if !state.lifted {
            win.refresh();
            return;
        }
        let messages = self.messages(drag.dragged(), &state);
        let unchanged = messages
            .iter()
            .all(|msg| matches!(msg, Msg::Store(Action::PushToast { .. })));
        if !unchanged {
            if let Some(under) = pinned_row_drop(&state, &messages) {
                crate::press_telemetry::note_pinned_row_drop(under);
            }
            note_drop_counts(&state, &messages);
            if let Some(pinned) = split_lane_joined(&messages, &self.pins) {
                crate::press_telemetry::note_split_joined_lane(pinned);
            }
        }
        let home_page = state
            .page
            .as_ref()
            .is_none_or(|p| Some(p) == state.home.as_ref());
        let lanes = (self.current && home_page).then(|| DropLanes {
            order: self.order.clone(),
            pins: self.pins.clone(),
            groups: self.groups.clone(),
            splits: self.splits.clone(),
            folded: self.folded.clone(),
        });
        settle_after(&self.window, drag.dragged(), &state, unchanged, lanes);
        for msg in messages {
            self.emit.send(msg, win, cx);
        }
        win.refresh();
    }

    fn drop_kind(
        &self,
        tab: &TabId,
        state: &DragState,
    ) -> Option<crate::press_telemetry::SidebarDrop> {
        use crate::press_telemetry::SidebarDrop;
        let spot = state.spot.as_ref()?;
        if state.group.is_some() || state.folder.is_some() {
            return None;
        }
        let known = self.pins.contains_key(tab) || self.splits.contains_key(tab);
        if matches!(spot, DropSpot::Group(_) | DropSpot::Pane(..)) {
            return None;
        }
        Some(match spot {
            DropSpot::Split(_, SplitHalf::Left) => SidebarDrop::SplitLeft,
            DropSpot::Split(_, SplitHalf::Right) => SidebarDrop::SplitRight,
            _ if !known => SidebarDrop::OtherProfile,
            DropSpot::Tile(_) | DropSpot::Folder(..) => SidebarDrop::Tile,
            DropSpot::BeforeRow(_)
            | DropSpot::AfterRow(_)
            | DropSpot::RowsEnd
            | DropSpot::PinnedEnd
            | DropSpot::Group(_)
            | DropSpot::Pane(..) => SidebarDrop::Gap,
        })
    }

    pub fn messages(&self, tab: &TabId, state: &DragState) -> Vec<Msg> {
        if let Some(pane) = state.pane.as_ref() {
            return self.pane_messages(tab, pane, state);
        }
        let mut out = self.placed_messages(tab, state);
        if !matches!(out.as_slice(), [Msg::Store(Action::DropPinnedRows { .. })])
            && let Some(block) = self.split_block(tab, state)
        {
            out.push(Msg::Store(block));
        }
        out
    }

    fn split_block(&self, tab: &TabId, state: &DragState) -> Option<Action> {
        split_row_id(tab)?;
        let panes = self.dragged_tabs(tab, state);
        let lead = panes.first()?;
        if !self.pins.contains_key(lead) {
            return None;
        }
        let before = match self.row_spot(state.spot.clone()?) {
            DropSpot::BeforeRow(target) => match self.folded.get(&target) {
                Some(head) => head
                    .above(|t| panes.contains(t))
                    .cloned()
                    .or_else(|| next_outside(&self.order, &head.first, &panes)),
                None if panes.contains(&target) => next_outside(&self.order, &target, &panes),
                None => Some(target),
            },
            DropSpot::AfterRow(target) => {
                let last = self.folded.get(&target).map_or(&target, |head| &head.last);
                next_outside(&self.order, last, &panes)
            }
            DropSpot::RowsEnd | DropSpot::PinnedEnd => None,
            DropSpot::Tile(_)
            | DropSpot::Folder(..)
            | DropSpot::Split(..)
            | DropSpot::Group(_)
            | DropSpot::Pane(..) => return None,
        };
        Some(Action::MoveTabs {
            tabs: panes,
            window: ardia_state::WindowId::from(self.window.as_str()),
            before,
        })
    }

    fn pane_messages(&self, tab: &TabId, pane: &PaneDrag, state: &DragState) -> Vec<Msg> {
        match state.spot.as_ref() {
            None => Vec::new(),
            Some(DropSpot::Pane(_, index)) => pane_swaps(&pane.panes, &pane.order_at(*index)),
            Some(DropSpot::Split(target, half)) => self.split_drop(tab, target, *half),
            Some(
                DropSpot::BeforeRow(_)
                | DropSpot::AfterRow(_)
                | DropSpot::RowsEnd
                | DropSpot::PinnedEnd
                | DropSpot::Tile(_)
                | DropSpot::Folder(..)
                | DropSpot::Group(_),
            ) => {
                let placed = self.placed_messages(tab, state);
                if placed.is_empty() {
                    return placed;
                }
                let mut out = vec![Msg::Store(Action::RemoveFromSplit { tab: tab.clone() })];
                out.extend(placed);
                out
            }
        }
    }

    fn hold_group_messages(&self, tab: &TabId, target: &TabId, state: &DragState) -> Vec<Msg> {
        let mut out = self.placed_at(
            tab,
            state,
            self.row_spot(DropSpot::AfterRow(target.clone())),
        );
        let split = self
            .splits
            .get(target)
            .filter(|_| split_row_id(target).is_some());
        if out.is_empty() {
            return out;
        }
        let mut tabs = split.map_or_else(|| vec![target.clone()], |s| s.panes.clone());
        for moving in self.dragged_tabs(tab, state) {
            if !tabs.contains(&moving) {
                tabs.push(moving);
            }
        }
        out.push(Msg::Store(Action::CreateGroup {
            tabs,
            name: String::new(),
        }));
        out
    }

    fn placed_messages(&self, tab: &TabId, state: &DragState) -> Vec<Msg> {
        let Some(spot) = state.spot.clone() else {
            return Vec::new();
        };
        if let DropSpot::Group(target) = &spot {
            return self.hold_group_messages(tab, target, state);
        }
        self.placed_at(tab, state, self.row_spot(spot))
    }

    fn placed_at(&self, tab: &TabId, state: &DragState, spot: DropSpot) -> Vec<Msg> {
        if let Some(group) = state.group.clone() {
            if let Some(home) = state.home.as_ref().filter(|home| *home != &self.profile) {
                let place = group_drop_place(
                    &self.order,
                    &self.pins,
                    &self.groups,
                    &self.folded,
                    &group,
                    &spot,
                    &state.group_members,
                );
                return cross_profile_group_drop(group, home, &self.profile, place);
            }
            return self.group_messages(group, &spot, &state.group_members);
        }
        let folder = state.folder.as_ref().map(|(_, members)| members.to_vec());
        if let Some(members) = &folder
            && members
                .first()
                .is_none_or(|lead| self.pins.contains_key(lead))
        {
            return folder_drop_messages(
                &self.tiles,
                &self.order,
                &self.pins,
                &self.groups,
                &self.folded,
                &self.window,
                &spot,
                members,
            );
        }
        let moving: Vec<TabId> = match (folder, &spot) {
            (Some(_), DropSpot::Split(..) | DropSpot::Folder(..)) => return Vec::new(),
            (Some(members), _) => members,
            (None, DropSpot::Split(..)) => vec![tab.clone()],
            (None, _) => self.dragged_tabs(tab, state),
        };
        let Some(lead) = moving.first().cloned() else {
            return Vec::new();
        };
        let after_target = |target: &TabId| next_outside(&self.order, target, &moving);
        let before_target = |target: &TabId| {
            if moving.contains(target) {
                after_target(target)
            } else {
                Some(target.clone())
            }
        };
        if matches!(spot, DropSpot::Group(_) | DropSpot::Pane(..)) {
            return Vec::new();
        }
        let beside_fold = match &spot {
            DropSpot::BeforeRow(key) | DropSpot::AfterRow(key) => {
                self.folded.get(key).map(|head| {
                    let before = if matches!(spot, DropSpot::AfterRow(_)) {
                        after_target(&head.last)
                    } else {
                        head.above(|t| moving.contains(t))
                            .cloned()
                            .or_else(|| after_target(&head.first))
                    };
                    let pin = self.pins.get(key).cloned().flatten();
                    (before, head.parent.clone(), pin)
                })
            }
            _ => None,
        };
        if !self.pins.contains_key(&lead) && !matches!(spot, DropSpot::Split(..)) {
            if let Some((before, group, pin)) = beside_fold {
                let lane = match pin {
                    Some(TabPin::Row) => ardia_state::actions::ProfileLane::Row,
                    _ => ardia_state::actions::ProfileLane::List(group),
                };
                return vec![Msg::Store(Action::DropTabsInProfile {
                    tabs: moving,
                    profile: self.profile.clone(),
                    before,
                    lane,
                })];
            }
            let before = match &spot {
                DropSpot::BeforeRow(target) => before_target(target),
                DropSpot::AfterRow(target) => after_target(target),
                DropSpot::Tile(index) | DropSpot::Folder(_, index) => {
                    let dragged = state.folder.as_ref().map(|(folder, _)| folder.as_str());
                    self.tiles
                        .iter()
                        .filter(|t| {
                            dragged.is_none()
                                || self
                                    .pins
                                    .get(*t)
                                    .and_then(Option::as_ref)
                                    .and_then(TabPin::folder)
                                    .map(|f| f.id.as_str())
                                    != dragged
                        })
                        .nth(*index)
                        .cloned()
                }
                DropSpot::RowsEnd
                | DropSpot::PinnedEnd
                | DropSpot::Split(..)
                | DropSpot::Group(_)
                | DropSpot::Pane(..) => None,
            };
            let lane = match &spot {
                DropSpot::Tile(_) | DropSpot::Folder(..) => ardia_state::actions::ProfileLane::Tile,
                DropSpot::PinnedEnd => ardia_state::actions::ProfileLane::Row,
                DropSpot::BeforeRow(target) | DropSpot::AfterRow(target)
                    if matches!(self.pins.get(target), Some(Some(TabPin::Row))) =>
                {
                    ardia_state::actions::ProfileLane::Row
                }
                DropSpot::BeforeRow(target) | DropSpot::AfterRow(target) => {
                    ardia_state::actions::ProfileLane::List(self.groups.get(target).cloned())
                }
                DropSpot::RowsEnd
                | DropSpot::Split(..)
                | DropSpot::Group(_)
                | DropSpot::Pane(..) => ardia_state::actions::ProfileLane::List(None),
            };
            return vec![Msg::Store(Action::DropTabsInProfile {
                tabs: moving,
                profile: self.profile.clone(),
                before,
                lane,
            })];
        }
        if self.profile.is_incognito() && pins_on_drop(&spot, &self.pins) {
            return Vec::new();
        }
        let after = matches!(spot, DropSpot::AfterRow(_));
        match spot {
            DropSpot::Tile(_) | DropSpot::Folder(..) if split_row_id(tab).is_some() => Vec::new(),
            DropSpot::Folder(head, _) => vec![Msg::Store(Action::AddToTileFolder {
                tabs: moving,
                onto: head,
                before: None,
            })],
            DropSpot::Tile(index) => {
                let cells: Vec<&TabId> =
                    self.tiles.iter().filter(|t| !moving.contains(t)).collect();
                let before = cells.get(index).map(|t| (*t).clone());
                moving
                    .iter()
                    .map(|tab| Msg::DropTab {
                        tab: tab.clone(),
                        before: before.clone(),
                        group: None,
                        pin: Some(true),
                    })
                    .collect()
            }
            DropSpot::Split(target, half) => self.split_drop(tab, &target, half),
            DropSpot::RowsEnd => moving
                .iter()
                .map(|tab| Msg::DropTab {
                    tab: tab.clone(),
                    before: None,
                    group: None,
                    pin: Some(false),
                })
                .collect(),
            DropSpot::PinnedEnd => pinned_row_messages(&moving, None),
            DropSpot::Group(_) | DropSpot::Pane(..) => Vec::new(),
            DropSpot::BeforeRow(target) | DropSpot::AfterRow(target) => {
                let (before, group, target_pin) = match beside_fold {
                    Some(beside) => beside,
                    None => (
                        if after {
                            after_target(&target)
                        } else {
                            before_target(&target)
                        },
                        self.groups.get(&target).cloned(),
                        self.pins.get(&target).cloned().flatten(),
                    ),
                };
                if group.is_none() && matches!(target_pin, Some(TabPin::Row)) {
                    return pinned_row_messages(&moving, before);
                }
                let leaves_groups = group.is_none()
                    && before
                        .as_ref()
                        .is_some_and(|b| in_a_group(&self.groups, &self.folded, b));
                let placed_before = before.clone();
                let before = if leaves_groups { None } else { before };
                let mut out = Vec::new();
                for tab in &moving {
                    let moving_pin = self.pins.get(tab).cloned().flatten();
                    let pin = match target_pin {
                        Some(TabPin::Row) => {
                            if moving_pin != Some(TabPin::Row) {
                                out.push(Msg::Store(Action::PinTabs {
                                    tabs: vec![tab.clone()],
                                    pin: Some(TabPin::Row),
                                }));
                            }
                            None
                        }
                        _ => Some(false),
                    };
                    out.push(Msg::DropTab {
                        tab: tab.clone(),
                        before: before.clone(),
                        group: group.clone(),
                        pin,
                    });
                }
                if leaves_groups {
                    out.push(Msg::Store(Action::MoveTabs {
                        tabs: moving.clone(),
                        window: ardia_state::WindowId::from(self.window.as_str()),
                        before: placed_before,
                    }));
                }
                out
            }
        }
    }
}

impl DropContext {
    pub fn group_messages(
        &self,
        group: ardia_state::GroupId,
        spot: &DropSpot,
        members: &HashSet<TabId>,
    ) -> Vec<Msg> {
        group_drop_messages(
            &self.order,
            &self.pins,
            &self.groups,
            &self.folded,
            group,
            spot,
            members,
        )
    }
}

fn pins_on_drop(spot: &DropSpot, pins: &HashMap<TabId, Option<TabPin>>) -> bool {
    match spot {
        DropSpot::Tile(_) | DropSpot::Folder(..) => true,
        DropSpot::BeforeRow(target) | DropSpot::AfterRow(target) => {
            matches!(pins.get(target), Some(Some(TabPin::Row)))
        }
        DropSpot::PinnedEnd => true,
        DropSpot::Group(target) => matches!(pins.get(target), Some(Some(TabPin::Row))),
        DropSpot::RowsEnd | DropSpot::Split(..) | DropSpot::Pane(..) => false,
    }
}

pub fn pane_swaps(from: &[TabId], to: &[TabId]) -> Vec<Msg> {
    let mut now = from.to_vec();
    let mut out = Vec::new();
    for (at, wanted) in to.iter().enumerate() {
        let Some(found) = now.iter().position(|t| t == wanted) else {
            continue;
        };
        if found == at || at >= now.len() {
            continue;
        }
        out.push(Msg::Store(Action::SwapPanes {
            a: now[at].clone(),
            b: wanted.clone(),
        }));
        now.swap(at, found);
    }
    out
}

pub fn split_lane_joined(messages: &[Msg], pins: &HashMap<TabId, Option<TabPin>>) -> Option<bool> {
    #[derive(PartialEq)]
    enum Lane {
        Row,
        List,
        Tile,
    }
    let lane = |tab: &TabId| match pins.get(tab).and_then(Option::as_ref) {
        Some(pin) if pin.is_row() => Lane::Row,
        Some(_) => Lane::Tile,
        None => Lane::List,
    };
    messages.iter().find_map(|msg| match msg {
        Msg::Store(Action::DropIntoSplit { tab, anchor, .. }) => {
            let joined = lane(anchor);
            (joined != Lane::Tile && lane(tab) != joined).then_some(joined == Lane::Row)
        }
        _ => None,
    })
}

fn pinned_row_drop(state: &DragState, messages: &[Msg]) -> Option<bool> {
    let other_profile = messages
        .iter()
        .any(|m| matches!(m, Msg::Store(Action::DropTabsInProfile { .. })));
    (!other_profile
        && state.group.is_none()
        && state.folder.is_none()
        && pins_a_row(&state.frames, state.spot.as_ref()))
    .then(|| up_under_a_pinned_group(state))
}

pub(crate) fn up_under_a_pinned_group(state: &DragState) -> bool {
    let from_tab_list = state.kind == Some(DragKind::Row)
        && state.pane.is_none()
        && state
            .page
            .as_ref()
            .is_none_or(|p| Some(p) == state.home.as_ref())
        && state
            .source
            .as_ref()
            .is_some_and(|f| !f.pinned_section && !f.lane.pinned);
    from_tab_list
        && state.spot == Some(DropSpot::PinnedEnd)
        && state
            .frames
            .iter()
            .rfind(|f| f.pinned_section)
            .is_some_and(|f| f.lane.group.is_some() || folded_group_id(&f.tab).is_some())
}

fn note_drop_counts(state: &DragState, messages: &[Msg]) {
    let field = match (&state.spot, state.pane.is_some()) {
        (Some(DropSpot::Pane(..)), true) => Some("split_pane_reorders"),
        (Some(_), true) => Some("split_panes_dragged_out"),
        _ => None,
    };
    if let Some(field) = field {
        ardia_telemetry::counts::count(field);
    }
    let made = |made: fn(&Msg) -> bool| messages.iter().any(made);
    match &state.spot {
        Some(DropSpot::Group(_)) => ardia_telemetry::counts::count("tab_hold_groups_made"),
        Some(spot @ (DropSpot::BeforeRow(key) | DropSpot::AfterRow(key)))
            if !messages.is_empty() =>
        {
            let plain_tab = state.group.is_none() && state.folder.is_none();
            match state
                .lanes
                .as_ref()
                .and_then(|lanes| lanes.3.get(key))
                .map(|head| head.collapsed)
            {
                Some(true) => ardia_telemetry::counts::count("tab_drops_beside_folded_group"),
                Some(false) if plain_tab && matches!(spot, DropSpot::BeforeRow(_)) => {
                    ardia_telemetry::counts::count("tab_drops_before_open_group")
                }
                Some(false) if plain_tab && matches!(spot, DropSpot::AfterRow(_)) => {
                    ardia_telemetry::counts::count("tab_drops_after_open_group")
                }
                _ => {}
            }
        }
        Some(DropSpot::Split(..))
            if made(|m| matches!(m, Msg::Store(Action::DropIntoSplit { .. }))) =>
        {
            ardia_telemetry::counts::count("tab_hold_splits_made")
        }
        _ => {}
    }
}

fn pinned_row_messages(moving: &[TabId], before: Option<TabId>) -> Vec<Msg> {
    vec![Msg::Store(Action::DropPinnedRows {
        tabs: moving.to_vec(),
        before,
    })]
}

#[allow(clippy::too_many_arguments)]
pub fn folder_drop_messages(
    tiles: &[TabId],
    order: &[TabId],
    pins: &HashMap<TabId, Option<TabPin>>,
    groups: &HashMap<TabId, GroupId>,
    folded: &HashMap<TabId, FoldedHead>,
    window: &str,
    spot: &DropSpot,
    members: &[TabId],
) -> Vec<Msg> {
    let outside = |id: &&TabId| !members.contains(*id);
    let onto_row = matches!(
        spot,
        DropSpot::BeforeRow(target) | DropSpot::AfterRow(target)
            if matches!(pins.get(target), Some(Some(TabPin::Row)))
    );
    let folded_target = matches!(
        spot,
        DropSpot::BeforeRow(target) | DropSpot::AfterRow(target) if folded.contains_key(target)
    );
    let (before, group, pin) = match spot {
        DropSpot::Tile(index) => (
            tiles.iter().filter(outside).nth(*index).cloned(),
            None,
            Some(true),
        ),
        DropSpot::BeforeRow(target) => match folded.get(target) {
            Some(head) => (
                Some(
                    head.above(|t| members.contains(t))
                        .unwrap_or(&head.first)
                        .clone(),
                ),
                head.parent.clone(),
                Some(false),
            ),
            None => (
                Some(target.clone()),
                groups.get(target).cloned(),
                Some(false),
            ),
        },
        DropSpot::AfterRow(target) => {
            let (last, group) = match folded.get(target) {
                Some(head) => (&head.last, head.parent.clone()),
                None => (target, groups.get(target).cloned()),
            };
            (
                order
                    .iter()
                    .skip_while(|id| *id != last)
                    .skip(1)
                    .find(outside)
                    .cloned(),
                group,
                Some(false),
            )
        }
        DropSpot::RowsEnd => (None, None, Some(false)),
        DropSpot::PinnedEnd => return pinned_row_messages(members, None),
        DropSpot::Folder(..) | DropSpot::Split(..) | DropSpot::Group(_) | DropSpot::Pane(..) => {
            return Vec::new();
        }
    };
    let leaves_groups = pin != Some(true)
        && group.is_none()
        && before
            .as_ref()
            .is_some_and(|b| in_a_group(groups, folded, b));
    if onto_row && (folded_target || leaves_groups) {
        return pinned_row_messages(members, before);
    }
    let placed_before = before.clone();
    let before = if leaves_groups { None } else { before };
    let mut out = Vec::new();
    if onto_row {
        out.push(Msg::Store(Action::PinTabs {
            tabs: members.to_vec(),
            pin: Some(TabPin::Row),
        }));
    }
    out.extend(members.iter().map(|tab| Msg::DropTab {
        tab: tab.clone(),
        before: before.clone(),
        group: group.clone(),
        pin: if onto_row { None } else { pin },
    }));
    if leaves_groups {
        out.push(Msg::Store(Action::MoveTabs {
            tabs: members.to_vec(),
            window: ardia_state::WindowId::from(window),
            before: placed_before,
        }));
    }
    out
}

pub fn cross_profile_group_drop(
    group: GroupId,
    home: &ardia_state::ProfileId,
    target: &ardia_state::ProfileId,
    place: Option<ardia_state::actions::GroupPlace>,
) -> Vec<Msg> {
    let Some(place) = place else {
        return Vec::new();
    };
    if home == target || home.is_incognito() || target.is_incognito() {
        return Vec::new();
    }
    vec![Msg::Store(Action::MoveGroupToProfile {
        group,
        profile: target.clone(),
        background: false,
        place: Some(place),
    })]
}

pub fn group_drop_messages(
    order: &[TabId],
    pins: &HashMap<TabId, Option<TabPin>>,
    groups: &HashMap<TabId, GroupId>,
    folded: &HashMap<TabId, FoldedHead>,
    group: ardia_state::GroupId,
    spot: &DropSpot,
    members: &HashSet<TabId>,
) -> Vec<Msg> {
    group_drop_place(order, pins, groups, folded, &group, spot, members)
        .map(|place| {
            Msg::Store(Action::MoveGroup {
                group,
                before: place.before,
                pinned: place.pinned,
                parent: place.parent,
            })
        })
        .into_iter()
        .collect()
}

pub fn group_drop_place(
    order: &[TabId],
    pins: &HashMap<TabId, Option<TabPin>>,
    groups: &HashMap<TabId, GroupId>,
    folded: &HashMap<TabId, FoldedHead>,
    group: &GroupId,
    spot: &DropSpot,
    members: &HashSet<TabId>,
) -> Option<ardia_state::actions::GroupPlace> {
    let after = |target: &TabId| {
        order
            .iter()
            .skip_while(|id| *id != target)
            .skip(1)
            .find(|id| !members.contains(*id))
            .cloned()
    };
    let (before, anchor, parent) = match spot {
        DropSpot::BeforeRow(target) => match folded.get(target) {
            Some(head) => (
                head.above(|t| members.contains(t))
                    .cloned()
                    .or_else(|| after(&head.first)),
                Some(target.clone()),
                head.parent.clone(),
            ),
            None => (
                if members.contains(target) {
                    after(target)
                } else {
                    Some(target.clone())
                },
                Some(target.clone()),
                groups.get(target).cloned(),
            ),
        },
        DropSpot::AfterRow(target) => match folded.get(target) {
            Some(head) => (after(&head.last), Some(target.clone()), head.parent.clone()),
            None => (
                after(target),
                Some(target.clone()),
                groups.get(target).cloned(),
            ),
        },
        DropSpot::RowsEnd | DropSpot::PinnedEnd => (None, None, None),
        DropSpot::Tile(_)
        | DropSpot::Folder(..)
        | DropSpot::Split(..)
        | DropSpot::Group(_)
        | DropSpot::Pane(..) => return None,
    };
    let pinned = *spot == DropSpot::PinnedEnd
        || anchor
            .as_ref()
            .is_some_and(|t| matches!(pins.get(t), Some(Some(TabPin::Row))));
    let parent = parent.filter(|g| g != group);
    Some(ardia_state::actions::GroupPlace {
        before,
        pinned,
        parent,
    })
}

pub fn settle_after(
    window: &str,
    tab: &TabId,
    state: &DragState,
    cancel: bool,
    lanes: Option<DropLanes>,
) {
    if !state.lifted {
        return;
    }
    let m = Metrics::now();
    let now = crate::sidebar::motion_clock::now();
    let mut room = state.room.clone();
    let rows = !cancel
        && matches!(
            state.spot,
            Some(
                DropSpot::BeforeRow(_)
                    | DropSpot::AfterRow(_)
                    | DropSpot::RowsEnd
                    | DropSpot::PinnedEnd
            )
        );
    let to = if rows {
        drag_motion::slot_of(&state.frames, state.source.as_ref(), state.gap.as_ref(), m)
            .or_else(|| pinned_tail_slot(state))
    } else if cancel {
        let targets = if state.source.is_some() && state.kind == Some(DragKind::Row) {
            vec![(RoomKey::Source, m.pitch)]
        } else if state.kind == Some(DragKind::Group) {
            vec![(RoomKey::Source, state.group_height)]
        } else {
            Vec::new()
        };
        room.aim(&targets, now);
        state.source.as_ref().map(|f| point(f.left, f.top))
    } else {
        None
    };
    let shift = state.scrolled();
    let to = to.map(|at| point(at.x, at.y + shift));
    let landing = match (state.pointer, state.ghost.as_ref()) {
        (Some(pointer), Some(ghost))
            if state.kind != Some(DragKind::Tile)
                && (state.kind == Some(DragKind::Row) || rows)
                && (to.is_some() || (rows && lanes.is_some())) =>
        {
            let from = {
                let (dx, dy) = ghost.landing_shift();
                let scale = crate::scale::current();
                point(
                    f32::from(pointer.x - state.grab.x) + dx * scale,
                    f32::from(pointer.y - state.grab.y) + dy * scale,
                )
            };
            Some(drag_motion::Landing {
                ghost: ghost.clone(),
                from,
                to: to.unwrap_or(from),
                since: now,
                row: rows.then(|| {
                    state
                        .group
                        .as_ref()
                        .map(drag_motion::group_row_key)
                        .or_else(|| state.source.as_ref().map(|f| f.tab.clone()))
                        .unwrap_or_else(|| tab.clone())
                }),
                dropped_pass: crate::sidebar::list_motion::pass(window),
                followed: false,
                guessed: to.is_none(),
                placed: false,
            })
        }
        _ => None,
    };
    drag_motion::settle(
        window,
        drag_motion::Settle {
            source: tab.clone(),
            room,
            order: state.order.clone(),
            lanes: lanes.map(Rc::new),
            since: now,
            released_pass: None,
            released: state.kind == Some(DragKind::Tile),
            until_landed: cancel || landing.is_some(),
            landing,
            group: state.group.clone(),
        },
    );
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DropLanes {
    pub order: Rc<Vec<TabId>>,
    pub pins: Rc<HashMap<TabId, Option<TabPin>>>,
    pub groups: Rc<HashMap<TabId, GroupId>>,
    pub splits: SplitRows,
    pub folded: FoldedHeads,
}

fn pinned_tail_slot(state: &DragState) -> Option<Point<f32>> {
    if state.gap != Some(DropSpot::PinnedEnd) {
        return None;
    }
    let left = state.frames.first().or(state.source.as_ref())?.left;
    Some(point(left, state.pinned_tail?))
}

pub fn pinned_tail(c: &Chrome) -> AnyElement {
    let window = c.window.id.as_str();
    let height = drag_motion::pinned_end_room(window).unwrap_or(0.0);
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(Pixels::from(height))
        .child(crate::sidebar::list_motion::section_edge_probe(
            window,
            c.window.profile_id.as_str(),
            crate::sidebar::list_motion::SectionEdge::PinnedTail,
        ))
        .into_any_element()
}

pub fn next_after(order: &[TabId], target: &TabId, moving: &TabId) -> Option<TabId> {
    next_outside(order, target, std::slice::from_ref(moving))
}

pub fn next_outside(order: &[TabId], target: &TabId, moving: &[TabId]) -> Option<TabId> {
    let at = order.iter().position(|t| t == target)?;
    order[at + 1..]
        .iter()
        .find(|t| !moving.contains(t))
        .cloned()
}

pub fn tile_slot(
    grid: Bounds<Pixels>,
    total: usize,
    fit: GridFit,
    pointer: Point<Pixels>,
) -> usize {
    let gap = px(fit.gap);
    let height = px(fit.height);
    let width = fit.width;
    let columns = fit.columns.max(1);
    let rows = total.div_ceil(columns).max(1);
    let y = pointer.y - grid.origin.y + gap / 2.0;
    let x = pointer.x - grid.origin.x + gap / 2.0;
    let row = ((y / (height + gap)).floor().max(0.0) as usize).min(rows - 1);
    let column = ((x / (px(width) + gap)).floor().max(0.0) as usize).min(columns - 1);
    (row * columns + column).min(total.saturating_sub(1))
}

#[derive(Clone)]
pub struct GridTarget {
    pub window: String,
    pub emit: Emit,
    pub sidebar: Option<(f32, f32)>,
    pub cells: usize,
    pub home: Option<usize>,
    pub inner: f32,
    pub balanced: bool,
    pub scale: DeviceScale,
    pub heads: Rc<Vec<(TabId, bool)>>,
    pub folders: bool,
    pub can_folder: Rc<HashSet<TabId>>,
    pub current: bool,
    pub floor: f32,
}

fn index_head(heads: &[(TabId, bool)], gap: Option<usize>, slot: usize) -> Option<TabId> {
    let gap = gap.filter(|g| *g != slot)?;
    let index = if slot < gap { slot } else { slot - 1 };
    heads.get(index).map(|(h, _)| h.clone())
}

impl GridTarget {
    pub fn moved(&self, event: &DragMoveEvent<TabDrag>, win: &mut Window, cx: &mut App) {
        if !self.current {
            return;
        }
        let pointer = event.event.position;
        note_sidebar(&self.window, self.sidebar);
        self.aim(event.bounds, pointer, event.drag(cx).tab.clone(), win, cx);
        aim_edge(&self.window, &self.emit, self.sidebar, pointer, win, cx);
    }

    pub fn aim_resting(self) -> AnyElement {
        gpui::canvas(
            move |bounds, window, _| {
                if !self.current {
                    return;
                }
                let resting = with_drag(&self.window, |s| {
                    (s.lifted && !s.relift && s.tiles.is_none())
                        .then(|| s.pointer.zip(s.dragging.clone()))
                        .flatten()
                });
                if let Some((pointer, dragged)) = resting {
                    window.on_next_frame(move |window, cx| {
                        self.aim(bounds, pointer, dragged, window, cx)
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn aim(
        &self,
        bounds: Bounds<Pixels>,
        pointer: Point<Pixels>,
        dragged: TabId,
        win: &mut Window,
        cx: &mut App,
    ) {
        let total = self.cells + 1;
        let fit = fitted_grid(total, self.inner, self.balanced, self.scale);
        let width = fit.width;
        let floor = f32::from(px(self.floor));
        with_drag(&self.window, |s| {
            s.tiles = Some(bounds);
            s.tiles_floor = floor;
            s.pin_zone = false;
            s.tile_target = Some(width);
        });
        point_moved(&self.window, pointer, win, cx);
        if !with_drag(&self.window, |s| {
            s.lifted && s.kind != Some(DragKind::Group) && !drags_split(s)
        }) {
            return;
        }
        let was_over = with_drag(&self.window, |s| s.over_tiles);
        let floor = f32::from(bounds.bottom()) + floor;
        let inside_x = pointer.x >= bounds.origin.x && pointer.x <= bounds.right();
        let over = inside_x && over_pins(f32::from(pointer.y), floor, was_over);
        if !over {
            if was_over {
                with_drag(&self.window, |s| {
                    s.over_tiles = false;
                    s.hold = None;
                    if matches!(s.spot, Some(DropSpot::Tile(_) | DropSpot::Folder(..))) {
                        s.spot = None;
                    }
                });
                win.refresh();
            }
            return;
        }
        let slot = tile_slot(bounds, total, fit, pointer);
        let folders = self.folders && self.can_folder.contains(&dragged);
        let (gap, held) = with_drag(&self.window, |s| {
            let gap = match (&s.spot, s.over_tiles) {
                (Some(DropSpot::Tile(g) | DropSpot::Folder(_, g)), true) => *g,
                _ => self.home.unwrap_or(self.cells).min(self.cells),
            };
            (
                gap,
                s.hold.as_ref().filter(|h| h.ready).map(|h| h.head.clone()),
            )
        });
        let (index, part) = tile_part(
            bounds,
            slot,
            Some(gap),
            fit,
            pointer,
            folders,
            index_head(&self.heads, Some(gap), slot).is_some_and(|h| held.as_ref() == Some(&h)),
        );
        let spot = match (part, index) {
            (TilePart::Centre, Some(index)) => {
                let Some((head, is_folder)) = self.heads.get(index).cloned() else {
                    return;
                };
                let (fresh, ready, since) = with_drag(&self.window, |s| {
                    let same = s.hold.as_ref().is_some_and(|h| h.head == head);
                    if !same {
                        s.hold = Some(FolderHold {
                            head: head.clone(),
                            since: crate::sidebar::motion_clock::now(),
                            ready: is_folder,
                        });
                    }
                    let hold = s.hold.as_ref();
                    (
                        !same,
                        hold.is_some_and(|h| h.ready),
                        hold.map_or_else(crate::sidebar::motion_clock::now, |h| h.since),
                    )
                });
                if fresh && !ready {
                    arm_folder_later(&self.window, head.clone(), since, win, cx);
                }
                if ready {
                    DropSpot::Folder(head, gap)
                } else {
                    DropSpot::Tile(gap)
                }
            }
            (TilePart::Before, Some(index)) => {
                with_drag(&self.window, |s| s.hold = None);
                DropSpot::Tile(index)
            }
            (TilePart::After, Some(index)) => {
                with_drag(&self.window, |s| s.hold = None);
                DropSpot::Tile(index + 1)
            }
            _ => {
                with_drag(&self.window, |s| s.hold = None);
                DropSpot::Tile(gap)
            }
        };
        set_spot(&self.window, Some(spot), true, win);
    }
}

pub fn tile_gap_index(c: &Chrome) -> Option<usize> {
    with_drag(c.window.id.as_str(), |s| match s.spot {
        Some(DropSpot::Tile(index) | DropSpot::Folder(_, index)) if s.over_tiles => Some(index),
        _ => None,
    })
}

pub fn folder_target(c: &Chrome) -> Option<TabId> {
    with_drag(c.window.id.as_str(), |s| match &s.spot {
        Some(DropSpot::Folder(head, _)) if s.over_tiles => Some(head.clone()),
        _ => None,
    })
}

pub fn arm_folder(s: &mut DragState, head: &TabId, since: Instant) -> bool {
    let gap = match s.spot {
        Some(DropSpot::Tile(g)) => g,
        _ => return false,
    };
    match s.hold.as_mut() {
        Some(hold) if hold.head == *head && hold.since == since && !hold.ready && s.over_tiles => {
            hold.ready = true;
            s.spot = Some(DropSpot::Folder(head.clone(), gap));
            true
        }
        _ => false,
    }
}

fn arm_folder_later(window: &str, head: TabId, since: Instant, win: &mut Window, cx: &mut App) {
    let key = window.to_owned();
    win.spawn(cx, async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(FOLDER_HOLD_MS))
            .await;
        let _ = cx.update(|window, _| {
            let armed = with_drag(&key, |s| arm_folder(s, &head, since));
            if armed {
                window.refresh();
            }
        });
    })
    .detach();
}

fn tone_step(surface: RgbaColor, accent: RgbaColor, lightness: f64) -> RgbaColor {
    const ACCENT_SHARE: f64 = 0.32;
    const ACCENT_MIN_CHROMA: f64 = 0.02;
    const CHROMA_MAX: f64 = 0.07;
    const CHROMA_PER_LIGHTNESS: f64 = 0.3;
    let rgb = |c: RgbaColor| [f64::from(c.r), f64::from(c.g), f64::from(c.b)];
    let [l, a, b] = oklab(rgb(surface));
    let [_, pa, pb] = oklab(rgb(accent));
    let accent_chroma = pa.hypot(pb);
    let target = (l + lightness).clamp(0.0, 1.0);
    let own = a.hypot(b);
    let tinted = accent_chroma >= ACCENT_MIN_CHROMA;
    let wanted = if tinted {
        CHROMA_MAX
            .min(target * CHROMA_PER_LIGHTNESS)
            .min(own.max(accent_chroma * ACCENT_SHARE))
    } else {
        own
    };
    let (ua, ub) = if tinted {
        (pa / accent_chroma, pb / accent_chroma)
    } else if own > 1e-6 {
        (a / own, b / own)
    } else {
        (0.0, 0.0)
    };
    let at = |chroma: f64| from_oklab([target, ua * chroma, ub * chroma]);
    let in_gamut = |v: [f64; 3]| v.iter().all(|c| *c >= -1e-4 && *c <= 1.0 + 1e-4);
    let mut chroma = wanted;
    if !in_gamut(at(wanted)) {
        let (mut inside, mut outside) = (0.0, wanted);
        for _ in 0..16 {
            let mid = (inside + outside) / 2.0;
            if in_gamut(at(mid)) {
                inside = mid;
            } else {
                outside = mid;
            }
        }
        chroma = inside;
    }
    let [r, g, b] = at(chroma);
    RgbaColor {
        r: r.clamp(0.0, 1.0) as f32,
        g: g.clamp(0.0, 1.0) as f32,
        b: b.clamp(0.0, 1.0) as f32,
        a: 1.0,
    }
}

fn sidebar_surface(c: &Chrome) -> (RgbaColor, RgbaColor) {
    let theme = &c.look.theme;
    let [top, bottom] = theme.window_tint;
    let sidebar_color = if theme.custom.is_some() {
        top
    } else {
        RgbaColor {
            r: (top.r + bottom.r) / 2.0,
            g: (top.g + bottom.g) / 2.0,
            b: (top.b + bottom.b) / 2.0,
            a: 1.0,
        }
    };
    let accent = if theme.custom.is_some() {
        sidebar_color
    } else {
        theme.backdrop.tint.color
    };
    (sidebar_color.opaque(), accent)
}

fn sidebar_tones(c: &Chrome) -> (RgbaColor, RgbaColor) {
    let (sidebar_color, accent) = sidebar_surface(c);
    (c.look.theme.roles.tab_selected.over(sidebar_color), accent)
}

pub const MIN_PANE_TEXT_CONTRAST: f32 = 4.5;
const MIN_SHOWN_PANE_DISTANCE: f32 = 0.04;
const PANE_REACH: [f64; 5] = [1.0, 1.5, 2.0, 3.0, 4.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneSteps {
    pub rest: f64,
    pub hover: f64,
    pub pressed: f64,
    pub selected: f64,
}

pub const DARK_PANE_STEPS: PaneSteps = PaneSteps {
    rest: 0.06,
    hover: 0.09,
    pressed: 0.12,
    selected: 0.14,
};

pub const LIGHT_PANE_STEPS: PaneSteps = PaneSteps {
    rest: -0.04,
    hover: -0.06,
    pressed: -0.08,
    selected: 0.05,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneColors {
    pub rest: RgbaColor,
    pub hover: RgbaColor,
    pub pressed: RgbaColor,
    pub selected: RgbaColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneTones {
    pub rest: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub selected: Hsla,
}

fn text_contrast(ink: RgbaColor, fill: RgbaColor) -> f32 {
    ink.over(fill).contrast_ratio(fill)
}

fn shown_pane(
    surface: RgbaColor,
    accent: RgbaColor,
    step: f64,
    ink: RgbaColor,
    rest: RgbaColor,
) -> RgbaColor {
    let candidates = [step, -step, -2.2 * step].map(|s| tone_step(surface, accent, s));
    candidates
        .iter()
        .copied()
        .find(|fill| {
            text_contrast(ink, *fill) >= MIN_PANE_TEXT_CONTRAST
                && fill.distance(rest) >= MIN_SHOWN_PANE_DISTANCE
        })
        .unwrap_or_else(|| {
            candidates
                .iter()
                .copied()
                .fold(candidates[0], |best, fill| {
                    if text_contrast(ink, fill) > text_contrast(ink, best) {
                        fill
                    } else {
                        best
                    }
                })
        })
}

pub fn pane_colors(
    surface: RgbaColor,
    accent: RgbaColor,
    dark: bool,
    ink: RgbaColor,
    selected_ink: RgbaColor,
) -> PaneColors {
    let steps = if dark {
        DARK_PANE_STEPS
    } else {
        LIGHT_PANE_STEPS
    };
    let readable = |step: f64| text_contrast(ink, tone_step(surface, accent, step));
    let sign = if readable(steps.rest) >= MIN_PANE_TEXT_CONTRAST
        || readable(steps.rest) >= readable(-steps.rest)
    {
        1.0
    } else {
        -1.0
    };
    let reach = PANE_REACH
        .iter()
        .copied()
        .find(|k| readable(sign * k * steps.rest) >= MIN_PANE_TEXT_CONTRAST)
        .unwrap_or(4.0);
    let at = |step: f64| tone_step(surface, accent, sign * (step + (reach - 1.0) * steps.rest));
    let rest = at(steps.rest);
    PaneColors {
        rest,
        hover: at(steps.hover),
        pressed: at(steps.pressed),
        selected: shown_pane(surface, accent, steps.selected, selected_ink, rest),
    }
}

pub fn pane_steps(
    surface: RgbaColor,
    accent: RgbaColor,
    dark: bool,
    ink: RgbaColor,
) -> (RgbaColor, RgbaColor) {
    let colors = pane_colors(surface, accent, dark, ink, ink);
    (colors.rest, colors.hover)
}

pub fn active_pane_tones(c: &Chrome) -> (Hsla, Hsla) {
    let (selected, accent) = sidebar_tones(c);
    let (rest, hover) = pane_steps(selected, accent, c.p.dark, c.look.theme.roles.text_tab);
    (hsla(rest), hsla(hover))
}

pub fn split_pane_tones(c: &Chrome, row_active: bool) -> PaneTones {
    let (sidebar_color, accent) = sidebar_surface(c);
    let roles = &c.look.theme.roles;
    let surface = if row_active {
        roles.tab_selected.over(sidebar_color)
    } else {
        roles.tab_hover.over(sidebar_color)
    };
    let colors = pane_colors(
        surface,
        accent,
        c.p.dark,
        roles.text_tab,
        c.look.theme.row_selected_text,
    );
    PaneTones {
        rest: hsla(colors.rest),
        hover: hsla(colors.hover),
        pressed: hsla(colors.pressed),
        selected: hsla(colors.selected),
    }
}

pub fn ghost_fill(c: &Chrome) -> Hsla {
    let theme = &c.look.theme;
    let [top, bottom] = theme.window_tint;
    let sidebar_color = if theme.custom.is_some() {
        top
    } else {
        RgbaColor {
            r: (top.r + bottom.r) / 2.0,
            g: (top.g + bottom.g) / 2.0,
            b: (top.b + bottom.b) / 2.0,
            a: 1.0,
        }
    };
    let selected = theme.roles.tab_selected.over(sidebar_color.opaque());
    let accent = if theme.custom.is_some() {
        sidebar_color
    } else {
        theme.backdrop.tint.color
    };
    let ink = theme.row_selected_text;
    let light_ink = ink.contrast_ratio(RgbaColor::BLACK) > ink.contrast_ratio(RgbaColor::WHITE);
    let step = if light_ink {
        -GHOST_STEP_DEEPER
    } else {
        GHOST_STEP_LIGHTER
    };
    hsla(tone_step(selected, accent, step))
}

#[derive(Clone)]
pub enum GhostArt {
    Folder {
        id: gpui::SharedString,
        side: f32,
        palette: crate::sidebar::group_list::FolderPalette,
    },
    Mosaic(Vec<Vec<Favicon>>),
    Panes(crate::sidebar::split_rules::GhostPanes),
}

fn ghost_icon(ghost: &Ghost, tile: bool) -> AnyElement {
    match &ghost.art {
        Some(GhostArt::Folder { id, side, palette }) => {
            crate::sidebar::group_list::folder_art(id.clone(), false, *side, *palette)
                .into_any_element()
        }
        Some(GhostArt::Mosaic(rows)) if tile => {
            let cell = crate::sidebar::folders::MOSAIC_CELL;
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_around()
                .children(rows.iter().map(|row| {
                    div()
                        .flex()
                        .items_center()
                        .justify_around()
                        .children(row.iter().map(|favicon| {
                            div()
                                .flex_none()
                                .size(px(cell))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_favicon(favicon, cell, &ghost.p))
                        }))
                }))
                .into_any_element()
        }
        _ => render_favicon(&ghost.favicon, 16., &ghost.p),
    }
}

#[derive(Clone)]
pub struct Ghost {
    pub window: String,
    pub title: gpui::SharedString,
    pub favicon: Favicon,
    pub p: Palette,
    pub tokens: SidebarTokens,
    pub fill: Hsla,
    pub ink: Hsla,
    pub row_width: f32,
    pub tile_width: f32,
    pub kind: DragKind,
    pub title_size: f32,
    pub card: crate::content::drag_card::DragCard,
    pub art: Option<GhostArt>,
    pub count: usize,
    pub chip: Option<(f32, f32)>,
    pub lead: (f32, f32),
}

pub struct GhostView {
    pub ghost: Ghost,
    look: Option<GhostLook>,
    card: crate::content::drag_card::CardMotion,
}

impl std::fmt::Debug for Ghost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ghost").field("title", &self.title).finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LookTarget {
    w: f32,
    h: f32,
    corner: f32,
    shift_x: f32,
    shift_y: f32,
    tile: f32,
    pane: f32,
}

#[derive(Clone, Copy, Debug)]
struct GhostLook {
    target: LookTarget,
    w: drag_motion::Slide,
    h: drag_motion::Slide,
    corner: drag_motion::Slide,
    shift_x: drag_motion::Slide,
    shift_y: drag_motion::Slide,
    tile: drag_motion::Slide,
    pane: drag_motion::Slide,
}

impl GhostLook {
    fn new(t: LookTarget) -> Self {
        let at = |v: f32| drag_motion::Slide::resting(v, drag_motion::MORPH_OMEGA);
        GhostLook {
            target: t,
            w: at(t.w),
            h: at(t.h),
            corner: at(t.corner),
            shift_x: at(t.shift_x),
            shift_y: at(t.shift_y),
            tile: at(t.tile),
            pane: at(t.pane),
        }
    }

    fn aim(&mut self, t: LookTarget, now: Instant) {
        if self.target == t {
            return;
        }
        self.target = t;
        self.w.aim(t.w, now);
        self.h.aim(t.h, now);
        self.corner.aim(t.corner, now);
        self.shift_x.aim(t.shift_x, now);
        self.shift_y.aim(t.shift_y, now);
        self.tile.aim(t.tile, now);
        self.pane.aim(t.pane, now);
    }

    fn moving(&self, now: Instant) -> bool {
        [
            self.w,
            self.h,
            self.corner,
            self.shift_x,
            self.shift_y,
            self.tile,
            self.pane,
        ]
        .iter()
        .any(|s| s.moving(now))
    }
}

impl Drop for GhostView {
    fn drop(&mut self) {
        let state = with_drag(&self.ghost.window, |s| s.clone());
        let inside = match (state.pointer, state.sidebar_px) {
            (Some(pointer), Some((left, width))) => {
                let x = f32::from(pointer.x);
                x >= left && x <= left + width
            }
            _ => false,
        };
        if let Some(tab) = state.dragging.as_ref().filter(|_| inside) {
            settle_after(&self.ghost.window, tab, &state, true, None);
        }
        end(&self.ghost.window);
    }
}

impl Ghost {
    pub fn landing_shift(&self) -> (f32, f32) {
        match self.chip {
            Some((_, offset)) => (-offset, -drag_motion::PANE_INSET),
            None => self.lead,
        }
    }

    pub fn view(&self) -> GhostView {
        GhostView {
            ghost: self.clone(),
            look: None,
            card: crate::content::drag_card::CardMotion::default(),
        }
    }
}

impl Ghost {
    pub fn new(c: &Chrome, tab: &Tab, kind: DragKind, row_width: f32, tile_width: f32) -> Self {
        Ghost {
            window: c.window.id.as_str().to_owned(),
            title: crate::window::chrome::tab_title(tab),
            favicon: c.favicon(tab),
            p: *c.p,
            tokens: row_look::tokens_of(c),
            fill: ghost_fill(c),
            ink: c.p.text_selected,
            row_width,
            tile_width,
            kind,
            title_size: row_look::title_size(c),
            card: crate::content::drag_card::DragCard::new(c, &tab.id),
            art: None,
            count: 1,
            chip: None,
            lead: (0.0, 0.0),
        }
    }
}

pub fn ghost_face(
    ghost: &Ghost,
    w: f32,
    h: f32,
    radius: f32,
    tile: bool,
    lifted: f32,
) -> gpui::Div {
    let (dark_alpha, light_alpha, blur, y) = DRAG_GHOST_SHADOW;
    let alpha = if ghost.p.dark {
        dark_alpha
    } else {
        light_alpha
    };
    let panes = match &ghost.art {
        Some(GhostArt::Panes(panes)) if !tile => Some(panes.clone()),
        _ => None,
    };
    let labelled = !tile && panes.is_none();
    div()
        .w(px(w))
        .h(px(h))
        .rounded(px(radius))
        .shadow(vec![shadow(Hsla::black().opacity(alpha * lifted), y, blur)])
        .child(
            div()
                .size_full()
                .rounded(px(radius))
                .when(tile, |d| d.continuous_corners())
                .opacity(GHOST_OPACITY)
                .bg(ghost.fill)
                .border(px(0.5))
                .border_color(ghost.tokens.drag_border)
                .flex()
                .items_center()
                .overflow_hidden()
                .when(tile, |d| d.justify_center())
                .when(labelled, |d| {
                    d.pl(px(sidebar::ROW_CONTENT_LEFT))
                        .pr(px(sidebar::ROW_TRAILING))
                        .gap(px(row_look::SPACE_M))
                })
                .when_some(panes, |d, panes| {
                    d.child(crate::sidebar::split_rules::ghost_pane_chips(
                        &panes, ghost.ink, &ghost.p,
                    ))
                })
                .when(tile || labelled, |d| d.child(ghost_icon(ghost, tile)))
                .when(labelled, |d| {
                    d.child(
                        fade_label(ghost.title.clone(), ghost.ink, ghost.title_size)
                            .weight(if ghost.kind == DragKind::Group {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .line_height(18.),
                    )
                }),
        )
        .when(ghost.count > 1 && ghost.art.is_none(), |d| {
            d.relative().child(ghost_count(ghost))
        })
}

fn ghost_count(ghost: &Ghost) -> AnyElement {
    let (top, right) = GHOST_BADGE_OFFSET;
    div()
        .absolute()
        .top(px(top))
        .right(px(right))
        .debug_selector(|| "drag-ghost-count".into())
        .child(
            crate::primitives::controls::badge(ghost.count.to_string(), &ghost.p)
                .tone(crate::primitives::controls::BadgeTone::Accent),
        )
        .into_any_element()
}

fn retarget_after_relift(key: &str, win: &mut Window, cx: &mut App) {
    let start = with_drag(key, |s| {
        let start = s.relift && s.dragging.is_some() && !s.relift_queued;
        s.relift_queued |= start;
        start
    });
    if !start {
        return;
    }
    let key = key.to_owned();
    win.spawn(cx, async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let more = cx
                .update(|window, cx| {
                    if retarget(&key, window, cx) {
                        window.refresh();
                    }
                    with_drag(&key, |s| s.relift && s.dragging.is_some())
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        }
        with_drag(&key, |s| s.relift_queued = false);
    })
    .detach();
}

impl Render for GhostView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = crate::sidebar::motion_clock::now();
        let ghost = &self.ghost;
        let m = Metrics::now();
        retarget_after_relift(&ghost.window, window, cx);
        let state = with_drag(&ghost.window, |s| {
            (
                s.dragging.is_some(),
                s.lifted,
                s.over_tiles,
                s.spot.clone(),
                s.pointer,
                s.grab,
                s.frames.clone(),
                s.source.clone(),
                s.gap.clone(),
                s.scrolled(),
                s.on_page,
                s.page_target,
                s.tile_target,
                s.sidebar_px,
            )
        });
        let (
            dragging,
            lifted,
            over_tiles,
            spot,
            pointer,
            grab,
            frames,
            source,
            gap,
            scrolled,
            on_page,
            page_target,
            tile_target,
            sidebar_px,
        ) = state;
        let over_profiles = with_drag(&ghost.window, |s| s.over_profile.is_some());
        let tile_kind = ghost.kind == DragKind::Tile;
        let tile_face = over_tiles
            || tile_kind
                && !matches!(
                    spot,
                    Some(
                        DropSpot::BeforeRow(_)
                            | DropSpot::AfterRow(_)
                            | DropSpot::RowsEnd
                            | DropSpot::PinnedEnd
                    )
                );
        let pane = match (&spot, pointer) {
            (Some(DropSpot::Split(target, half)), Some(pointer)) => frames
                .iter()
                .find(|f| &f.tab == target && !full_split(&ghost.window, target))
                .map(|f| {
                    let top = drag_motion::shown_top(f, &frames, source.as_ref(), gap.as_ref(), m);
                    let slot = drag_motion::pane_slot(f, top + scrolled, *half, m);
                    (slot, pointer - grab)
                }),
            _ => None,
        };
        let scale = crate::scale::current();
        let points = |v: Pixels| f32::from(v) / scale;
        let anchored_at = |w: f32, h: f32| {
            let lead = if tile_kind {
                w * TILE_GHOST_POINTER
            } else {
                w / 2.0
            };
            (points(grab.x) - lead, points(grab.y) - h / 2.0)
        };
        let in_capsule = !lifted || matches!(spot, Some(DropSpot::Pane(..)));
        let chip = ghost.chip.filter(|_| !tile_face);
        let chip_shift = match chip {
            Some(_) if in_capsule => (0.0, 0.0),
            Some(_) | None => ghost.landing_shift(),
        };
        let base = if tile_kind {
            (
                ghost.tile_width,
                sidebar::pinned_tile_height(),
                sidebar::PINNED_TILE_RADIUS,
            )
        } else if let Some((width, _)) = chip.filter(|_| in_capsule) {
            (
                width,
                sidebar::row_height() - drag_motion::PANE_INSET * 2.0,
                (row_look::chrome_radius() - drag_motion::PANE_INSET).max(0.0),
            )
        } else {
            (
                ghost.row_width,
                sidebar::row_height(),
                row_look::chrome_radius(),
            )
        };
        let target = if let Some((slot, origin)) = pane {
            LookTarget {
                w: points(slot.size.width),
                h: points(slot.size.height),
                corner: (row_look::chrome_radius() - drag_motion::PANE_INSET).max(0.0),
                shift_x: points(slot.origin.x - origin.x),
                shift_y: points(slot.origin.y - origin.y),
                tile: 0.0,
                pane: 1.0,
            }
        } else if matches!(spot, Some(DropSpot::Group(_))) {
            let side = sidebar::row_height() - drag_motion::PANE_INSET * 2.0;
            let (shift_x, shift_y) = anchored_at(side, side);
            LookTarget {
                w: side,
                h: side,
                corner: (row_look::chrome_radius() - drag_motion::PANE_INSET).max(0.0),
                shift_x,
                shift_y,
                tile: 1.0,
                pane: 0.0,
            }
        } else if tile_face != tile_kind {
            let (w, h, corner) = if tile_face {
                (
                    tile_target.unwrap_or(ghost.tile_width),
                    sidebar::pinned_tile_height(),
                    sidebar::PINNED_TILE_RADIUS,
                )
            } else {
                (
                    ghost.row_width,
                    sidebar::row_height(),
                    row_look::chrome_radius(),
                )
            };
            let (shift_x, shift_y) = anchored_at(w, h);
            LookTarget {
                w,
                h,
                corner,
                shift_x,
                shift_y,
                tile: if tile_face { 1.0 } else { 0.0 },
                pane: 0.0,
            }
        } else {
            LookTarget {
                w: base.0,
                h: base.1,
                corner: base.2,
                shift_x: chip_shift.0,
                shift_y: chip_shift.1,
                tile: if tile_kind { 1.0 } else { 0.0 },
                pane: 0.0,
            }
        };
        let look = self.look.get_or_insert_with(|| GhostLook::new(target));
        look.aim(target, now);
        let moving = look.moving(now);
        let tile_shown = look.tile.value(now) > 0.5;
        let pane_shown = look.pane.value(now);
        let hidden = !dragging || !lifted;
        self.card.aim(dragging && on_page && !page_target, now);
        if moving || self.card.moving(now) {
            window.request_animation_frame();
        }
        if dragging && on_page {
            let shown = self.card.progress(now).filter(|_| !page_target);
            return div().children(shown.map(|progress| {
                let pill = crate::content::drag_card::CardFrame {
                    x: 0.0,
                    y: 0.0,
                    w: look.w.value(now),
                    h: look.h.value(now),
                };
                let frame = crate::content::drag_card::card_frame(
                    pill,
                    [points(grab.x), points(grab.y)],
                    progress,
                );
                if progress <= 0.0 {
                    div()
                        .absolute()
                        .left(px(frame.x))
                        .top(px(frame.y))
                        .child(ghost_face(
                            ghost,
                            frame.w,
                            frame.h,
                            look.corner.value(now),
                            tile_shown,
                            1.0,
                        ))
                } else {
                    crate::content::drag_card::drag_card(&ghost.card, frame)
                }
            }));
        }
        let face = div()
            .absolute()
            .top(px(GHOST_CLIP_ROOM + look.shift_y.value(now)))
            .opacity(
                (1.0 - pane_shown)
                    * if over_profiles {
                        crate::sidebar::drag_profiles::GHOST_OVER_PROFILES
                    } else {
                        1.0
                    },
            )
            .child(ghost_face(
                ghost,
                look.w.value(now),
                look.h.value(now),
                look.corner.value(now),
                tile_shown,
                1.0 - pane_shown,
            ));
        let origin_x = pointer.map(|p| points(p.x - grab.x));
        let clip = match (origin_x, sidebar_px, pane) {
            (Some(origin_x), Some((left, width)), None) => {
                Some((left / scale - origin_x, width / scale))
            }
            _ => None,
        };
        let (clip_left, clip_width) = clip.unwrap_or((
            look.shift_x.value(now).min(0.0) - GHOST_CLIP_ROOM,
            look.w.value(now) + look.shift_x.value(now).abs() + 2.0 * GHOST_CLIP_ROOM,
        ));
        div()
            .when(hidden, |d| d.invisible())
            .relative()
            .left(px(clip_left))
            .top(px(-GHOST_CLIP_ROOM))
            .w(px(clip_width.max(0.0)))
            .h(px(look.h.value(now)
                + look.shift_y.value(now).abs()
                + 2.0 * GHOST_CLIP_ROOM))
            .overflow_hidden()
            .child(face.left(px(look.shift_x.value(now) - clip_left)))
    }
}

pub const EDGE_GLOW_FILL: [(f32, f32); 4] = [(0.0, 0.0), (0.2, 1.0), (0.8, 1.0), (1.0, 0.0)];
pub const EDGE_GLOW_FADE: [(f32, f32); 5] = [
    (0.0, 1.0),
    (0.15, 0.75),
    (0.35, 0.42),
    (0.6, 0.15),
    (1.0, 0.0),
];

pub fn edge_fade(edge: Edge) -> Vec<(f32, f32)> {
    match edge {
        Edge::Left => EDGE_GLOW_FADE.to_vec(),
        Edge::Right => EDGE_GLOW_FADE
            .iter()
            .rev()
            .map(|(at, alpha)| (1.0 - at, *alpha))
            .collect(),
    }
}

pub fn edge_glow(c: &Chrome) -> Option<AnyElement> {
    let edge = with_drag(c.window.id.as_str(), |s| s.edge)?;
    let rect = c.layout.shown_sidebar()?;
    let color = row_look::tokens_of(c).edge_glow;
    let fade = edge_fade(edge);
    let x = match edge {
        Edge::Left => rect.x,
        Edge::Right => rect.x + rect.w - EDGE_GLOW_WIDTH,
    };
    Some(
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(point(px(x), px(rect.y)))
                .child(
                    div()
                        .w(px(EDGE_GLOW_WIDTH))
                        .h(px(rect.h))
                        .relative()
                        .child(
                            crate::primitives::gradient_fill::gradient_fill(color, &EDGE_GLOW_FILL)
                                .fade(&fade),
                        )
                        .with_animation(
                            "edge-glow",
                            gpui::Animation::new(Duration::from_millis(180)),
                            |d, t| d.opacity(t),
                        ),
                ),
        )
        .with_priority(1)
        .into_any_element(),
    )
}

pub fn pin_slot_zone(c: &Chrome) -> AnyElement {
    let tokens = row_look::tokens_of(c);
    let lit = with_drag(c.window.id.as_str(), |s| s.over_tiles);
    div()
        .w_full()
        .h(px(sidebar::pinned_tile_height()))
        .rounded(px(sidebar::PINNED_TILE_RADIUS))
        .border(px(1.5))
        .border_dashed()
        .border_color(tokens.drop_mark)
        .bg(hsla(c.look.theme.roles.drop_zone_fill))
        .opacity(if lit { 1.0 } else { 0.0 })
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Pin, 13., tokens.drop_mark))
        .into_any_element()
}

pub fn pin_field_zone(c: &Chrome) -> Option<AnyElement> {
    if !c.sections.tiles.is_empty() {
        return None;
    }
    let window = c.window.id.as_str().to_owned();
    let (shown, lit) = with_drag(&window, |s| {
        (s.dragging.is_some() && s.lifted, s.over_tiles && s.pin_zone)
    });
    if !shown {
        return None;
    }
    let tokens = row_look::tokens_of(c);
    let emit = c.emit.clone();
    let sidebar = c.layout.shown_sidebar().map(|r| (r.x, r.w));
    let drops = DropContext::new(c);
    Some(
        div()
            .id("pin-field-zone")
            .debug_selector(|| "pin-field-zone".into())
            .absolute()
            .inset_0()
            .rounded(px(row_look::chrome_radius()))
            .border(px(if lit { 1.5 } else { 1.0 }))
            .border_dashed()
            .border_color(if lit {
                tokens.drop_mark
            } else {
                tokens.drag_border
            })
            .bg(tokens.drag_silhouette)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(
                Icon::Pin,
                13.,
                if lit {
                    tokens.drop_mark
                } else {
                    c.p.text_secondary
                },
            ))
            .on_drag_move::<TabDrag>(move |event, win, cx| {
                pin_zone_moved(
                    &window,
                    &emit,
                    sidebar,
                    event.bounds,
                    event.event.position,
                    win,
                    cx,
                )
            })
            .on_drop(move |drag: &TabDrag, win, cx| drops.drop(drag, win, cx))
            .into_any_element(),
    )
}

fn pin_zone_moved(
    window: &str,
    emit: &Emit,
    sidebar: Option<(f32, f32)>,
    zone: Bounds<Pixels>,
    pointer: Point<Pixels>,
    win: &mut Window,
    cx: &mut App,
) {
    note_sidebar(window, sidebar);
    let width = f32::from(zone.size.width) / crate::scale::current();
    let placed = with_drag(window, |s| {
        let placed = s.tiles != Some(zone) || !s.pin_zone;
        s.tiles = Some(zone);
        s.pin_zone = true;
        s.tile_target = Some(width);
        placed
    });
    point_moved(window, pointer, win, cx);
    aim_edge(window, emit, sidebar, pointer, win, cx);
    if placed && retarget(window, win, cx) {
        win.refresh();
    }
}

pub fn pin_slot_pitch() -> f32 {
    sidebar::pinned_tile_height() + sidebar::PINNED_TILE_GAP
}

fn pin_slot_shown(c: &Chrome) -> bool {
    !c.layout.sidebar_field
        && crate::sidebar::pinned_shown()
        && c.sections.tiles.is_empty()
        && with_drag(c.window.id.as_str(), |s| s.dragging.is_some() && s.lifted)
}

fn pin_gap_now(window: &str, now: Instant) -> (f32, bool) {
    with_drag(window, |s| {
        s.pin_gap
            .map_or((0.0, false), |g| (g.value(now), g.moving(now)))
    })
}

pub fn pin_slot_gap(c: &Chrome) -> Option<AnyElement> {
    if c.layout.sidebar_field || !crate::sidebar::pinned_shown() || !c.sections.tiles.is_empty() {
        return None;
    }
    let (height, moving) = pin_gap_now(c.window.id.as_str(), crate::sidebar::motion_clock::now());
    (height > 0.0 || moving).then(|| {
        div()
            .flex_none()
            .h(px(height))
            .when(moving, |d| d.child(crate::sidebar::tab_row::frame_pump()))
            .into_any_element()
    })
}

pub fn pin_slot_overlay(c: &Chrome) -> Option<AnyElement> {
    if !pin_slot_shown(c) {
        return None;
    }
    let window = c.window.id.as_str().to_owned();
    let (gap, _) = pin_gap_now(&window, crate::sidebar::motion_clock::now());
    let lit = with_drag(&window, |s| s.over_tiles && s.pin_zone);
    let first_row_top = c.layout.first_row_top;
    let region_height = if lit {
        first_row_top + sidebar::pinned_tile_height()
    } else {
        first_row_top - sidebar::row_gap()
    };
    let tokens = row_look::tokens_of(c);
    let emit = c.emit.clone();
    let sidebar_rect = c.layout.shown_sidebar().map(|r| (r.x, r.w));
    let drops = DropContext::new(c);
    Some(
        div()
            .absolute()
            .top_0()
            .left(px(sidebar::INSET))
            .right(px(sidebar::INSET))
            .child(
                div()
                    .id("pin-slot-region")
                    .debug_selector(|| "pin-slot-region".into())
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(region_height.max(0.0)))
                    .on_drag_move::<TabDrag>(move |event, win, cx| {
                        pin_zone_moved(
                            &window,
                            &emit,
                            sidebar_rect,
                            event.bounds,
                            event.event.position,
                            win,
                            cx,
                        )
                    })
                    .on_drop(move |drag: &TabDrag, win, cx| drops.drop(drag, win, cx)),
            )
            .child(
                div()
                    .debug_selector(|| "pin-slot-zone".into())
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(first_row_top))
                    .h(px(sidebar::pinned_tile_height()))
                    .opacity((gap / pin_slot_pitch()).clamp(0.0, 1.0))
                    .rounded(px(sidebar::PINNED_TILE_RADIUS))
                    .border(px(1.5))
                    .border_dashed()
                    .border_color(tokens.drop_mark)
                    .bg(hsla(c.look.theme.roles.drop_zone_fill))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Pin, 13., tokens.drop_mark)),
            )
            .into_any_element(),
    )
}

pub fn row_ghost_width(c: &Chrome) -> f32 {
    (c.layout.sidebar_width - 2.0 * sidebar::INSET).max(0.0)
}

pub fn order(c: &Chrome) -> Rc<Vec<TabId>> {
    DropContext::new(c).order
}

#[cfg(test)]
mod tests {
    fn frame_at(tab: &str, top: f32, pinned: bool, group: Option<&str>) -> super::RowFrame {
        super::RowFrame {
            tab: super::TabId::from(tab),
            top,
            left: 9.0,
            width: 172.0,
            lane: super::Lane {
                pinned: pinned && group.is_none(),
                group: group.map(super::GroupId::new),
            },
            pinned_section: pinned,
            splits: true,
            panes: 1,
            open_group: false,
        }
    }

    #[test]
    fn dropping_pinned_rows_at_the_end_sends_one_store_action() {
        use super::*;
        let tabs = [TabId::from("a"), TabId::from("mail")];
        assert!(matches!(
            pinned_row_messages(&tabs, None).as_slice(),
            [Msg::Store(Action::DropPinnedRows { tabs: moved, before: None })] if moved == &tabs
        ));
    }

    #[test]
    fn a_drop_into_another_profile_is_not_a_pinned_row_drop_here() {
        use super::*;
        let state = DragState {
            kind: Some(DragKind::Row),
            spot: Some(DropSpot::PinnedEnd),
            frames: Rc::new(vec![
                frame_at("m", 40.0, true, Some("g")),
                frame_at("l", 120.0, false, None),
            ]),
            source: Some(frame_at("s", 200.0, false, None)),
            ..DragState::default()
        };
        let home = vec![Msg::DropTab {
            tab: TabId::from("s"),
            before: None,
            group: None,
            pin: None,
        }];
        assert_eq!(pinned_row_drop(&state, &home), Some(true));
        let away = vec![Msg::Store(Action::DropTabsInProfile {
            tabs: vec![TabId::from("s")],
            profile: ardia_state::ProfileId::new("work"),
            before: None,
            lane: ardia_state::actions::ProfileLane::Row,
        })];
        assert_eq!(pinned_row_drop(&state, &away), None);
    }

    #[test]
    fn only_a_tab_list_row_dropped_under_a_pinned_group_or_its_folded_row_counts_as_under_it() {
        use super::*;
        let folded = drag_motion::group_row_key(&GroupId::new("g"));
        let state = |last: RowFrame, source: Option<RowFrame>| DragState {
            kind: Some(DragKind::Row),
            spot: Some(DropSpot::PinnedEnd),
            frames: Rc::new(vec![
                frame_at("p", 0.0, true, None),
                last,
                frame_at("l", 120.0, false, None),
            ]),
            source,
            ..DragState::default()
        };
        let from_list = Some(frame_at("s", 200.0, false, None));
        let member = frame_at("m", 40.0, true, Some("g"));
        let head = frame_at(folded.as_str(), 40.0, true, None);
        assert!(up_under_a_pinned_group(&state(
            member.clone(),
            from_list.clone()
        )));
        assert!(up_under_a_pinned_group(&state(head, from_list.clone())));
        assert!(!up_under_a_pinned_group(&state(
            frame_at("r", 40.0, true, None),
            from_list.clone()
        )));
        assert!(!up_under_a_pinned_group(&state(
            member.clone(),
            Some(frame_at("s", 10.0, true, None))
        )));
        assert!(
            !up_under_a_pinned_group(&state(member.clone(), None)),
            "a tile or a tab from another profile has no row here"
        );
        let mut pane = state(member.clone(), from_list.clone());
        pane.pane = Some(PaneDrag {
            split: TabId::from("~split:x"),
            panes: Rc::new(vec![TabId::from("s"), TabId::from("o")]),
            from: 0,
            lead: 0.0,
            content: 172.0,
        });
        assert!(!up_under_a_pinned_group(&pane), "a split pane dragged out");
        let mut away = state(member.clone(), from_list.clone());
        away.home = Some(ardia_state::ProfileId::default_profile());
        away.page = Some(ardia_state::ProfileId::new("work"));
        assert!(
            !up_under_a_pinned_group(&away),
            "dropped in another profile"
        );
        let mut aimed_in = state(member, from_list);
        aimed_in.spot = Some(DropSpot::AfterRow(TabId::from("m")));
        assert!(!up_under_a_pinned_group(&aimed_in));
    }

    #[test]
    fn a_drag_that_pages_to_another_profile_measures_that_page_again() {
        use super::*;
        let home = ardia_state::ProfileId::default_profile();
        let work = ardia_state::ProfileId::new("work");
        let old_scroll = gpui::ScrollHandle::new();
        let new_scroll = gpui::ScrollHandle::new();
        let mut s = DragState {
            dragging: Some(TabId::from("t")),
            lifted: true,
            home: Some(home.clone()),
            spot: Some(DropSpot::RowsEnd),
            frames: Rc::new(vec![crate::sidebar::drag_motion::RowFrame {
                tab: TabId::from("h"),
                top: 0.0,
                left: 0.0,
                width: 10.0,
                lane: crate::sidebar::drag_motion::Lane {
                    pinned: false,
                    group: None,
                },
                pinned_section: false,
                splits: false,
                panes: 1,
                open_group: false,
            }]),
            scroll: Some(old_scroll),
            ..DragState::default()
        };
        let lanes: LaneTables = (Rc::default(), Rc::default(), Rc::default(), Rc::default());
        let order = Rc::new(vec![TabId::from("w")]);
        assert!(!follow_page(
            &mut s,
            &home,
            lanes.clone(),
            order.clone(),
            new_scroll.clone()
        ));
        assert!(follow_page(
            &mut s,
            &work,
            lanes.clone(),
            order.clone(),
            new_scroll.clone()
        ));
        assert!(s.relift && s.frames.is_empty() && s.spot.is_none());
        assert_eq!(s.order.as_slice(), order.as_slice());
        assert!(!follow_page(
            &mut s,
            &work,
            lanes.clone(),
            order.clone(),
            new_scroll.clone()
        ));
        assert!(follow_page(&mut s, &home, lanes, order, new_scroll));
        assert_eq!(s.page, Some(home));
    }

    #[test]
    fn a_split_row_is_one_target_carrying_its_panes_and_its_lead_lane() {
        use super::*;
        let (a, b, c) = (TabId::from("a"), TabId::from("b"), TabId::from("c"));
        let key = split_row_key("s1");
        let pins: HashMap<TabId, Option<TabPin>> =
            [(a.clone(), None), (b.clone(), None), (c.clone(), None)].into();
        let splits: HashMap<TabId, SplitRow> = [(
            key.clone(),
            SplitRow {
                panes: vec![a.clone(), b],
                size: 2,
                stacked: false,
            },
        )]
        .into();
        let lanes: LaneTables = (Rc::new(pins), Rc::default(), Rc::new(splits), Rc::default());
        let rows = vec![
            (a, 40.0, 0.0, 100.0),
            (key.clone(), 40.0, 0.0, 100.0),
            (c.clone(), 77.0, 0.0, 100.0),
        ];
        let (frames, source) = row_snapshot(rows, &c, &lanes);
        assert_eq!(source.map(|f| f.tab), Some(c));
        assert_eq!(frames.len(), 1, "a stale pane row never targets on its own");
        assert_eq!(frames[0].tab, key);
        assert_eq!(frames[0].panes, 2);
        assert!(frames[0].splits);
        assert_eq!(split_row_id(&key), Some("s1"));
    }

    #[test]
    fn only_the_windows_own_profile_page_takes_drops() {
        let home = ardia_state::ProfileId::default_profile();
        let work = ardia_state::ProfileId::new("work");
        assert_eq!(super::page_of(None, &home), (home.clone(), true));
        assert_eq!(super::page_of(Some(&home), &home), (home.clone(), true));
        assert_eq!(super::page_of(Some(&work), &home), (work, false));
    }

    #[test]
    fn a_folder_hold_restarted_after_leaving_waits_its_own_time() {
        use super::*;
        let head = TabId::from("head");
        let first = Instant::now();
        let again = first + Duration::from_millis(150);
        let mut s = DragState {
            spot: Some(DropSpot::Tile(2)),
            over_tiles: true,
            hold: Some(FolderHold {
                head: head.clone(),
                since: again,
                ready: false,
            }),
            ..DragState::default()
        };
        assert!(!arm_folder(&mut s, &head, first));
        assert_eq!(s.spot, Some(DropSpot::Tile(2)));
        assert!(arm_folder(&mut s, &head, again));
        assert_eq!(s.spot, Some(DropSpot::Folder(head, 2)));
    }

    #[test]
    fn split_pane_tones_read_translucent_ink_over_the_pane_like_the_old_app() {
        use ardia_theme::RgbaColor;
        let surface = RgbaColor::new(0.38, 0.38, 0.38, 1.0);
        let grey = RgbaColor::new(0.5, 0.5, 0.5, 1.0);
        let ink = RgbaColor::new(1.0, 1.0, 1.0, 0.6);
        let tones = super::pane_colors(surface, grey, true, ink, ink);
        assert!(tones.rest.luminance() < surface.luminance());
        assert!(tones.hover.luminance() < tones.rest.luminance());
        assert!(tones.pressed.luminance() < tones.hover.luminance());
        let opaque = RgbaColor::new(1.0, 1.0, 1.0, 1.0);
        let bright = super::pane_colors(surface, grey, true, opaque, opaque);
        assert!(bright.rest.luminance() > surface.luminance());
        assert!(bright.selected.distance(bright.rest) >= super::MIN_SHOWN_PANE_DISTANCE);
    }

    #[test]
    fn dropped_links_and_text_open_web_pages_only() {
        let items = gpui::ExternalItems {
            paths: Vec::new(),
            urls: vec![
                " https://example.com/a ".into(),
                "ftp://x.test/".into(),
                "https:///nohost".into(),
            ],
            text: Some("ardia.dev".into()),
        };
        let urls = dropped_item_urls(&items);
        assert_eq!(urls[0], "https://example.com/a");
        assert_eq!(urls.len(), 2);
        assert!(urls[1].contains("ardia.dev"));
        let prose = gpui::ExternalItems {
            paths: Vec::new(),
            urls: Vec::new(),
            text: Some("two words".into()),
        };
        assert!(dropped_item_urls(&prose).is_empty());
    }

    use super::*;
    use gpui::size;

    fn id(s: &str) -> TabId {
        TabId::from(s)
    }

    #[test]
    fn a_split_drop_names_the_lane_the_dragged_tab_joins_like_the_old_app() {
        let (list, row, other, tile) = (id("list"), id("row"), id("other"), id("tile"));
        let pins: HashMap<TabId, Option<TabPin>> = [
            (list.clone(), None),
            (other.clone(), None),
            (row.clone(), Some(TabPin::Row)),
            (tile.clone(), Some(TabPin::Tile { folder: None })),
        ]
        .into();
        let split = |tab: &TabId, anchor: &TabId| {
            vec![Msg::Store(Action::DropIntoSplit {
                tab: tab.clone(),
                anchor: anchor.clone(),
                side: ardia_state::splits::SplitSide::Left,
            })]
        };
        assert_eq!(split_lane_joined(&split(&list, &row), &pins), Some(true));
        assert_eq!(split_lane_joined(&split(&row, &list), &pins), Some(false));
        assert_eq!(split_lane_joined(&split(&tile, &row), &pins), Some(true));
        assert_eq!(split_lane_joined(&split(&list, &other), &pins), None);
        assert_eq!(split_lane_joined(&split(&list, &tile), &pins), None);
        assert_eq!(split_lane_joined(&[], &pins), None);
    }

    fn row_at(y: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(
            point(gpui::px(0.), gpui::px(y)),
            size(gpui::px(200.), gpui::px(h)),
        )
    }

    #[test]
    fn a_row_flips_its_gap_only_past_its_drawn_centre() {
        let tab = id("t");
        let plain = row_at(100., sidebar::row_height());
        assert_eq!(
            row_spot(plain, false, point(gpui::px(10.), gpui::px(110.)), &tab),
            DropSpot::BeforeRow(tab.clone())
        );
        assert_eq!(
            row_spot(plain, false, point(gpui::px(10.), gpui::px(120.)), &tab),
            DropSpot::AfterRow(tab.clone())
        );
        let gapped = row_at(100., sidebar::row_height() + sidebar::row_pitch());
        assert_eq!(
            row_spot(gapped, true, point(gpui::px(10.), gpui::px(120.)), &tab),
            DropSpot::BeforeRow(tab.clone())
        );
    }

    #[test]
    fn the_pin_zone_keeps_six_points_of_hysteresis() {
        assert!(over_pins(103., 100., true));
        assert!(!over_pins(103., 100., false));
        assert!(over_pins(93., 100., false));
    }

    #[test]
    fn the_field_pin_zone_reaches_six_points_past_its_edges() {
        let zone = row_at(46., 34.);
        assert!(inside_zone(zone, point(gpui::px(-6.), gpui::px(40.))));
        assert!(!inside_zone(zone, point(gpui::px(-7.), gpui::px(60.))));
        assert!(inside_zone(zone, point(gpui::px(100.), gpui::px(86.))));
        assert!(!inside_zone(zone, point(gpui::px(100.), gpui::px(87.))));
        assert!(!inside_zone(zone, point(gpui::px(100.), gpui::px(39.))));
    }

    #[test]
    fn a_collapsed_group_takes_tabs_in_its_headers_middle_third() {
        assert!(into_group_band(100.0, 36.0, 118.0));
        assert!(into_group_band(100.0, 36.0, 106.5));
        assert!(!into_group_band(100.0, 36.0, 105.0));
        assert!(!into_group_band(100.0, 36.0, 131.0));
    }

    #[test]
    fn a_tile_takes_a_folder_only_near_its_middle() {
        let grid = Bounds::new(point(px(0.0), px(0.0)), size(px(178.0), px(100.0)));
        let width = 55.0;
        let fit = GridFit {
            columns: 3,
            width,
            gap: sidebar::PINNED_TILE_GAP,
            height: sidebar::pinned_tile_height(),
        };
        let centre = point(
            px(width * 1.5 + sidebar::PINNED_TILE_GAP),
            px(sidebar::pinned_tile_height() / 2.0),
        );
        assert_eq!(
            tile_part(grid, 1, Some(0), fit, centre, true, false),
            (Some(0), TilePart::Centre)
        );
        assert_eq!(
            tile_part(grid, 1, Some(0), fit, centre, false, false).1,
            TilePart::After
        );
        assert_eq!(
            tile_part(grid, 1, Some(1), fit, centre, true, false),
            (None, TilePart::Gap)
        );
        let edge = point(px(width + sidebar::PINNED_TILE_GAP + 4.0), px(10.0));
        assert_eq!(
            tile_part(grid, 1, Some(0), fit, edge, true, false).1,
            TilePart::Before
        );
        let held_edge = point(
            px(width + sidebar::PINNED_TILE_GAP + width * 0.12),
            px(10.0),
        );
        assert_eq!(
            tile_part(grid, 1, Some(0), fit, held_edge, true, false).1,
            TilePart::Before
        );
        assert_eq!(
            tile_part(grid, 1, Some(0), fit, held_edge, true, true).1,
            TilePart::Centre
        );
    }

    #[test]
    fn a_dropped_group_lands_before_the_row_after_its_gap() {
        let order = vec![id("a"), id("g1"), id("g2"), id("b"), id("c")];
        let groups: HashMap<TabId, GroupId> = [(id("c"), ardia_state::GroupId::new("other"))]
            .into_iter()
            .collect();
        let pins = HashMap::new();
        let folded = HashMap::new();
        let messages = |group: GroupId, spot: DropSpot, members: &HashSet<TabId>| {
            group_drop_messages(&order, &pins, &groups, &folded, group, &spot, members)
        };
        let members: HashSet<TabId> = [id("g1"), id("g2")].into_iter().collect();
        let group = ardia_state::GroupId::new("g");
        let after = messages(group.clone(), DropSpot::AfterRow(id("a")), &members);
        assert!(
            matches!(&after[..], [Msg::Store(Action::MoveGroup { before: Some(b), parent: None, pinned: false, .. })] if *b == id("b"))
        );
        let inside = messages(group.clone(), DropSpot::BeforeRow(id("c")), &members);
        assert!(
            matches!(&inside[..], [Msg::Store(Action::MoveGroup { parent: Some(p), .. })] if p.as_str() == "other")
        );
        let end = messages(group, DropSpot::RowsEnd, &members);
        assert!(matches!(
            &end[..],
            [Msg::Store(Action::MoveGroup {
                before: None,
                parent: None,
                ..
            })]
        ));
    }

    #[test]
    fn a_dropped_group_beside_a_folded_pinned_group_resolves_its_tabs_and_stays_pinned() {
        let order = vec![id("a1"), id("a2"), id("b1"), id("b2"), id("u1")];
        let key = drag_motion::group_row_key(&GroupId::new("top"));
        let pins: HashMap<TabId, Option<TabPin>> = [(key.clone(), Some(TabPin::Row))].into();
        let groups = HashMap::new();
        let folded: HashMap<TabId, FoldedHead> = [(
            key.clone(),
            FoldedHead {
                first: id("a1"),
                members: Rc::from([id("a1"), id("a2")]),
                last: id("a2"),
                parent: None,
                collapsed: true,
            },
        )]
        .into();
        let members: HashSet<TabId> = [id("b1"), id("b2")].into_iter().collect();
        let group = GroupId::new("bottom");
        let before = group_drop_messages(
            &order,
            &pins,
            &groups,
            &folded,
            group.clone(),
            &DropSpot::BeforeRow(key.clone()),
            &members,
        );
        assert!(matches!(
            &before[..],
            [Msg::Store(Action::MoveGroup { before: Some(b), pinned: true, parent: None, .. })] if *b == id("a1")
        ));
        let after = group_drop_messages(
            &order,
            &pins,
            &groups,
            &folded,
            group,
            &DropSpot::AfterRow(key),
            &members,
        );
        assert!(matches!(
            &after[..],
            [Msg::Store(Action::MoveGroup { before: Some(b), pinned: true, parent: None, .. })] if *b == id("u1")
        ));
    }

    #[test]
    fn a_first_nested_group_dropped_before_its_parent_head_anchors_before_the_parents_next_tab() {
        let order = vec![id("a1"), id("a2"), id("rest"), id("outside")];
        let parent_key = drag_motion::group_row_key(&GroupId::new("outer"));
        let pins: HashMap<TabId, Option<TabPin>> = [(parent_key.clone(), Some(TabPin::Row))].into();
        let groups = HashMap::new();
        let folded: HashMap<TabId, FoldedHead> = [(
            parent_key.clone(),
            FoldedHead {
                first: id("a1"),
                members: Rc::from([id("a1"), id("a2"), id("rest")]),
                last: id("rest"),
                parent: None,
                collapsed: false,
            },
        )]
        .into();
        let members: HashSet<TabId> = [id("a1"), id("a2")].into_iter().collect();
        let before = group_drop_messages(
            &order,
            &pins,
            &groups,
            &folded,
            GroupId::new("inner"),
            &DropSpot::BeforeRow(parent_key),
            &members,
        );
        assert!(matches!(
            &before[..],
            [Msg::Store(Action::MoveGroup { before: Some(b), pinned: true, parent: None, .. })] if *b == id("rest")
        ));
    }

    #[test]
    fn a_folder_dropped_before_a_pinned_row_becomes_pinned_rows() {
        let tiles = vec![id("f1"), id("f2")];
        let order = vec![id("f1"), id("f2"), id("r"), id("l")];
        let pins: HashMap<TabId, Option<TabPin>> = [
            (id("f1"), Some(TabPin::TILE)),
            (id("f2"), Some(TabPin::TILE)),
            (id("r"), Some(TabPin::Row)),
            (id("l"), None),
        ]
        .into_iter()
        .collect();
        let groups = HashMap::new();
        let folded = HashMap::new();
        let members = vec![id("f1"), id("f2")];
        let onto_row = folder_drop_messages(
            &tiles,
            &order,
            &pins,
            &groups,
            &folded,
            "w",
            &DropSpot::BeforeRow(id("r")),
            &members,
        );
        assert!(matches!(
            &onto_row[0],
            Msg::Store(Action::PinTabs { tabs, pin: Some(TabPin::Row) }) if *tabs == members
        ));
        assert!(onto_row[1..].iter().all(
            |m| matches!(m, Msg::DropTab { before: Some(b), pin: None, .. } if *b == id("r"))
        ));
        let onto_list = folder_drop_messages(
            &tiles,
            &order,
            &pins,
            &groups,
            &folded,
            "w",
            &DropSpot::BeforeRow(id("l")),
            &members,
        );
        assert!(onto_list.iter().all(
            |m| matches!(m, Msg::DropTab { before: Some(b), pin: Some(false), .. } if *b == id("l"))
        ));
    }

    #[test]
    fn a_folder_dropped_beside_a_folded_unpinned_or_nested_group_keeps_its_target_lane() {
        let tiles = vec![id("f1"), id("f2")];
        let order = vec![id("f1"), id("f2"), id("g1"), id("g2"), id("n1"), id("n2")];
        let members = vec![id("f1"), id("f2")];
        let pins: HashMap<TabId, Option<TabPin>> = [
            (id("f1"), Some(TabPin::TILE)),
            (id("f2"), Some(TabPin::TILE)),
            (id("g1"), None),
            (id("g2"), None),
            (id("n1"), None),
            (id("n2"), None),
        ]
        .into_iter()
        .collect();
        let groups: HashMap<TabId, GroupId> = [
            (id("g1"), GroupId::new("g")),
            (id("g2"), GroupId::new("g")),
            (id("n1"), GroupId::new("inner")),
            (id("n2"), GroupId::new("inner")),
        ]
        .into_iter()
        .collect();
        let g_key = drag_motion::group_row_key(&GroupId::new("g"));
        let n_key = drag_motion::group_row_key(&GroupId::new("inner"));
        let folded: HashMap<TabId, FoldedHead> = [
            (
                g_key.clone(),
                FoldedHead {
                    first: id("g1"),
                    members: Rc::from([id("g1"), id("g2")]),
                    last: id("g2"),
                    parent: None,
                    collapsed: true,
                },
            ),
            (
                n_key.clone(),
                FoldedHead {
                    first: id("n1"),
                    members: Rc::from([id("n1"), id("n2")]),
                    last: id("n2"),
                    parent: Some(GroupId::new("outer")),
                    collapsed: true,
                },
            ),
        ]
        .into_iter()
        .collect();
        let outside = folder_drop_messages(
            &tiles,
            &order,
            &pins,
            &groups,
            &folded,
            "w",
            &DropSpot::BeforeRow(g_key),
            &members,
        );
        assert_eq!(outside.len(), 3);
        assert!(outside[..2].iter().all(|m| matches!(
            m,
            Msg::DropTab {
                before: None,
                group: None,
                pin: Some(false),
                ..
            }
        )));
        assert!(matches!(
            &outside[2],
            Msg::Store(Action::MoveTabs { tabs, before: Some(b), .. }) if *tabs == members && *b == id("g1")
        ));
        let nested = folder_drop_messages(
            &tiles,
            &order,
            &pins,
            &groups,
            &folded,
            "w",
            &DropSpot::BeforeRow(n_key),
            &members,
        );
        assert_eq!(nested.len(), 2);
        assert!(nested.iter().all(|m| matches!(
            m,
            Msg::DropTab {
                before: Some(b),
                group: Some(p),
                pin: Some(false),
                ..
            } if *b == id("n1") && p.as_str() == "outer"
        )));
    }

    #[test]
    fn a_dragged_folder_moves_all_its_members_together() {
        let tiles = vec![id("a"), id("f1"), id("f2"), id("b")];
        let order = vec![id("a"), id("f1"), id("f2"), id("b"), id("r")];
        let members = vec![id("f1"), id("f2")];
        let groups = HashMap::new();
        let folded = HashMap::new();
        let first = folder_drop_messages(
            &tiles,
            &order,
            &HashMap::new(),
            &groups,
            &folded,
            "w",
            &DropSpot::Tile(0),
            &members,
        );
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(
            |m| matches!(m, Msg::DropTab { before: Some(b), pin: Some(true), .. } if *b == id("a"))
        ));
        let rows = folder_drop_messages(
            &tiles,
            &order,
            &HashMap::new(),
            &groups,
            &folded,
            "w",
            &DropSpot::RowsEnd,
            &members,
        );
        assert!(rows.iter().all(|m| matches!(
            m,
            Msg::DropTab {
                before: None,
                pin: Some(false),
                ..
            }
        )));
    }

    #[test]
    fn the_split_band_is_the_rows_middle_half() {
        let top = gpui::px(0.);
        assert!(!in_split_band(top, point(gpui::px(0.), gpui::px(8.))));
        assert!(in_split_band(top, point(gpui::px(0.), gpui::px(17.))));
        assert!(!in_split_band(top, point(gpui::px(0.), gpui::px(26.))));
    }

    #[test]
    fn an_outside_drag_gap_lasts_only_while_the_drag_keeps_arriving() {
        let window = "external-test";
        with_drag(window, |s| {
            s.spot = Some(DropSpot::AfterRow(id("b")));
            s.external_at = Some(Instant::now());
        });
        assert!(with_drag(window, |s| s.live()));
        let order = vec![id("a"), id("b"), id("c")];
        assert_eq!(external_index(window, &order), Some(2));
        assert!(!with_drag(window, |s| s.live()));
        with_drag(window, |s| {
            s.spot = Some(DropSpot::BeforeRow(id("a")));
            s.external_at = Some(Instant::now() - Duration::from_millis(EXTERNAL_HOLD_MS + 50));
        });
        assert_eq!(external_index(window, &order), None);
    }

    #[test]
    fn the_right_edge_glow_fades_toward_the_list() {
        let right = edge_fade(Edge::Right);
        assert_eq!(right.first(), Some(&(0.0, 0.0)));
        assert_eq!(right.last(), Some(&(1.0, 1.0)));
        assert_eq!(edge_fade(Edge::Left)[1], (0.15, 0.75));
    }

    #[test]
    fn edges_are_wide_bands_inside_the_sidebar() {
        let zone = edge_zone(0., 200., 1000., 1.);
        assert_eq!(edge_at(zone, 5., None), Some(Edge::Left));
        assert_eq!(edge_at(zone, 23., None), Some(Edge::Left));
        assert_eq!(edge_at(zone, 25., None), None);
        assert_eq!(edge_at(zone, 195., None), Some(Edge::Right));
        assert_eq!(edge_at(zone, 177., None), Some(Edge::Right));
        assert_eq!(edge_at(zone, 100., None), None);
        assert_eq!(edge_at(edge_zone(0., 60., 1000., 1.), 5., None), None);
    }

    #[test]
    fn overshooting_the_sidebar_keeps_the_edge() {
        let floating = edge_zone(300., 200., 1000., 1.);
        assert_eq!(edge_at(floating, 280., None), Some(Edge::Left));
        assert_eq!(edge_at(floating, 260., None), None);
        assert_eq!(edge_at(floating, 530., None), Some(Edge::Right));
        assert_eq!(edge_at(floating, 540., None), None);
        let docked_left = edge_zone(0., 240., 1000., 1.);
        assert_eq!(edge_at(docked_left, -20., None), Some(Edge::Left));
        assert_eq!(edge_at(docked_left, -32., None), Some(Edge::Left));
        let peeking_left = edge_zone(8., 240., 1000., 1.);
        assert_eq!(edge_at(peeking_left, -20., None), Some(Edge::Left));
        let docked_right = edge_zone(760., 240., 1000., 1.);
        assert_eq!(edge_at(docked_right, 1020., None), Some(Edge::Right));
        assert_eq!(edge_at(docked_right, 1032., None), Some(Edge::Right));
        let peeking_right = edge_zone(752., 240., 1000., 1.);
        assert_eq!(edge_at(peeking_right, 1020., None), Some(Edge::Right));
    }

    #[test]
    fn a_docked_sidebar_ignores_a_pointer_far_outside_its_window() {
        let docked_left = edge_zone(0., 240., 1000., 1.);
        assert_eq!(edge_at(docked_left, -33., None), None);
        assert_eq!(edge_at(docked_left, -400., None), None);
        assert_eq!(edge_at(docked_left, -400., Some(Edge::Left)), None);
        let peeking_left = edge_zone(8., 240., 1000., 1.);
        assert_eq!(edge_at(peeking_left, -400., None), None);
        let docked_right = edge_zone(760., 240., 1000., 1.);
        assert_eq!(edge_at(docked_right, 1033., None), None);
        assert_eq!(edge_at(docked_right, 1600., None), None);
        assert_eq!(edge_at(docked_right, 1600., Some(Edge::Right)), None);
        let peeking_right = edge_zone(752., 240., 1000., 1.);
        assert_eq!(edge_at(peeking_right, 1600., None), None);
        let scaled = edge_zone(0., 300., 1000., 1.5);
        assert_eq!(edge_at(scaled, -47., None), Some(Edge::Left));
        assert_eq!(edge_at(scaled, -49., None), None);
    }

    #[test]
    fn dropping_a_group_in_another_profile_moves_the_group_to_the_aimed_slot_and_lane() {
        let home = ardia_state::ProfileId::default_profile();
        let work = ardia_state::ProfileId::new("work");
        let incognito = ardia_state::ProfileId::incognito(&ardia_state::WindowId::new("w1"), &work);
        let group = GroupId::new("g1");
        let order = vec![id("pinned"), id("w1"), id("w2")];
        let pins = HashMap::from([
            (id("pinned"), Some(TabPin::Row)),
            (id("w1"), None),
            (id("w2"), None),
        ]);
        let members = HashSet::from([id("g-a"), id("g-b")]);
        let drop_on = |target: &ardia_state::ProfileId, spot: DropSpot| {
            let place = group_drop_place(
                &order,
                &pins,
                &HashMap::new(),
                &HashMap::new(),
                &group,
                &spot,
                &members,
            );
            cross_profile_group_drop(group.clone(), &home, target, place)
        };
        let placed = |spot: DropSpot| match drop_on(&work, spot).as_slice() {
            [
                Msg::Store(Action::MoveGroupToProfile {
                    group: g,
                    profile: p,
                    background: false,
                    place: Some(place),
                }),
            ] if *g == group && *p == work => place.clone(),
            other => panic!("{other:?}"),
        };
        let before_w1 = placed(DropSpot::BeforeRow(id("w1")));
        let before_w2 = placed(DropSpot::BeforeRow(id("w2")));
        assert_eq!(before_w1.before, Some(id("w1")));
        assert_eq!(before_w2.before, Some(id("w2")));
        assert!(!before_w1.pinned && !before_w2.pinned);
        let pinned_end = placed(DropSpot::PinnedEnd);
        assert!(pinned_end.pinned, "a drop on the pinned end pins the group");
        assert_eq!(pinned_end.before, None);
        assert!(placed(DropSpot::AfterRow(id("pinned"))).pinned);
        let rows_end = placed(DropSpot::RowsEnd);
        assert!(!rows_end.pinned, "a drop on the list end unpins the group");
        assert!(drop_on(&incognito, DropSpot::RowsEnd).is_empty());
        assert!(drop_on(&work, DropSpot::Tile(0)).is_empty());
        assert!(drop_on(&home, DropSpot::RowsEnd).is_empty());
    }

    #[test]
    fn an_armed_edge_survives_a_wobble_out_of_its_band() {
        let zone = edge_zone(300., 200., 1000., 1.);
        assert_eq!(edge_at(zone, 330., None), None);
        assert_eq!(edge_at(zone, 330., Some(Edge::Left)), Some(Edge::Left));
        assert_eq!(edge_at(zone, 335., Some(Edge::Left)), None);
        assert_eq!(edge_at(zone, 262., Some(Edge::Left)), Some(Edge::Left));
        assert_eq!(edge_at(zone, 470., Some(Edge::Right)), Some(Edge::Right));
        assert_eq!(edge_at(zone, 330., Some(Edge::Right)), None);
    }

    #[test]
    fn edge_bands_follow_the_ui_scale() {
        let zone = edge_zone(0., 300., 1000., 1.5);
        assert_eq!(edge_at(zone, 30., None), Some(Edge::Left));
        assert_eq!(edge_at(zone, 37., None), None);
        assert_eq!(edge_at(zone, 265., None), Some(Edge::Right));
    }

    #[test]
    fn the_edge_hold_is_short() {
        const { assert!(EDGE_HOLD_MS <= 350) };
        const { assert!(EDGE_HOLD_MS > SPLIT_HOLD_MS) };
    }

    fn edge_zone(left: f32, width: f32, window_width: f32, scale: f32) -> EdgeZone {
        EdgeZone {
            left,
            width,
            window_width,
            scale,
        }
    }

    #[test]
    fn only_tile_spots_and_pinned_rows_pin_on_drop() {
        let mut pins = HashMap::new();
        pins.insert(id("row"), Some(TabPin::Row));
        pins.insert(id("plain"), None);
        assert!(pins_on_drop(&DropSpot::Tile(0), &pins));
        assert!(pins_on_drop(&DropSpot::Folder(id("row"), 0), &pins));
        assert!(pins_on_drop(&DropSpot::BeforeRow(id("row")), &pins));
        assert!(!pins_on_drop(&DropSpot::AfterRow(id("plain")), &pins));
        assert!(!pins_on_drop(&DropSpot::RowsEnd, &pins));
    }

    #[test]
    fn dropped_files_become_file_urls() {
        let urls = dropped_file_urls(&[
            std::path::PathBuf::from("/tmp/a b.html"),
            std::path::PathBuf::from("relative.txt"),
        ]);
        assert_eq!(urls, vec!["file:///tmp/a%20b.html".to_owned()]);
    }

    #[test]
    fn a_tab_from_another_window_lands_before_the_row_under_it() {
        let rows = vec![(id("a"), 100.), (id("b"), 137.)];
        assert_eq!(incoming_before(&rows, 110., 34.), Incoming::Before(id("a")));
        assert_eq!(incoming_before(&rows, 130., 34.), Incoming::Before(id("b")));
        assert_eq!(incoming_before(&rows, 200., 34.), Incoming::End);
    }

    #[test]
    fn dropping_after_a_row_lands_before_the_next_one() {
        let order = vec![id("a"), id("b"), id("c")];
        assert_eq!(next_after(&order, &id("a"), &id("b")), Some(id("c")));
        assert_eq!(next_after(&order, &id("c"), &id("a")), None);
    }

    #[test]
    fn tile_slots_follow_the_grid() {
        let grid = row_at(0., 88.);
        let fit = GridFit {
            columns: 3,
            width: 62.,
            gap: sidebar::PINNED_TILE_GAP,
            height: sidebar::pinned_tile_height(),
        };
        assert_eq!(
            tile_slot(grid, 6, fit, point(gpui::px(5.), gpui::px(5.))),
            0
        );
        assert_eq!(
            tile_slot(grid, 6, fit, point(gpui::px(140.), gpui::px(60.))),
            5
        );
    }

    #[test]
    fn the_ghost_tone_stays_opaque_and_in_gamut() {
        let fill = tone_step(
            RgbaColor::hex(0x2A1E23),
            RgbaColor::hex(0x6E4BD8),
            -GHOST_STEP_DEEPER,
        );
        assert_eq!(fill.a, 1.0);
        assert!(fill.r <= 1.0 && fill.g >= 0.0);
    }
}
