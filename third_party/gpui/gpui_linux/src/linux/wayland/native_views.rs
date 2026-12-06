use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::NonNull,
    rc::{Rc, Weak},
};

use gpui::{Bounds, NativeViewId, PaintNativeView, ScaledPixels, Scene, point, size};
use gpui_util::ResultExt as _;
use wayland_backend::client::ObjectId;
use wayland_client::{
    Connection, Proxy, QueueHandle,
    protocol::{wl_subcompositor, wl_subsurface, wl_surface},
};

use crate::linux::{HostLoop, NativeViewFrame, NativeViewNotice, WaylandClientStatePtr};

const PARKED_POSITION: i32 = -1_000_000;

type FocusedCallback = Box<dyn FnMut(NativeViewId)>;
type KeyboardReleased = Box<dyn Fn()>;

thread_local! {
    static OWNERS: RefCell<HashMap<usize, (Weak<WaylandNativeViews>, NativeViewId)>> =
        RefCell::default();
    static SHELLS: RefCell<HashMap<u64, WaylandShellSurfaces>> = RefCell::default();
    static HOST: RefCell<Option<Rc<dyn HostLoop>>> = RefCell::default();
}

pub(crate) fn set_attached_host(host: Option<Rc<dyn HostLoop>>) {
    if let Some(host) = &host {
        watch_host_notices(host);
    }
    HOST.with_borrow_mut(|slot| *slot = host);
}

pub(crate) fn attached_host() -> Option<Rc<dyn HostLoop>> {
    HOST.with_borrow(|slot| slot.clone())
}

fn watch_host_notices(host: &Rc<dyn HostLoop>) {
    host.watch_native_views(Box::new(handle_notice));
}

pub(crate) fn handle_notice(notice: NativeViewNotice) {
    match notice {
        NativeViewNotice::Focused(surface) => {
            if let Some((views, id)) = owner_of(surface as usize) {
                views.notify_focused(id);
            }
        }
        NativeViewNotice::Gone(surface) => {
            if let Some((views, id)) = owner_of(surface as usize) {
                views.detach(id);
            }
            OWNERS.with_borrow_mut(|owners| {
                owners.remove(&(surface as usize));
            });
        }
    }
}

fn owner_of(key: usize) -> Option<(Rc<WaylandNativeViews>, NativeViewId)> {
    OWNERS.with_borrow(|owners| {
        let (views, id) = owners.get(&key)?;
        Some((views.upgrade()?, *id))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaylandShellSurfaces {
    pub surface: NonNull<c_void>,
    pub xdg_surface: NonNull<c_void>,
    pub toplevel: Option<NonNull<c_void>>,
}

pub fn wayland_shell_surfaces(surface: u64) -> Option<WaylandShellSurfaces> {
    SHELLS.with_borrow(|shells| shells.get(&surface).copied())
}

pub(crate) fn remember_shell(shell: WaylandShellSurfaces) {
    SHELLS.with_borrow_mut(|shells| {
        shells.insert(shell.surface.as_ptr() as usize as u64, shell);
    });
}

pub(crate) fn forget_shell(surface: NonNull<c_void>) {
    SHELLS.with_borrow_mut(|shells| {
        shells.remove(&(surface.as_ptr() as usize as u64));
    });
}

pub(crate) fn native_view_of_surface(
    surface: &ObjectId,
) -> Option<(Rc<WaylandNativeViews>, NativeViewId)> {
    owner_of(surface.as_ptr() as usize)
}

pub(crate) fn logical_rect(bounds: Bounds<ScaledPixels>, scale: f32) -> Option<Bounds<i32>> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let edge = |value: f32| {
        let logical = (value / scale).round();
        logical
            .is_finite()
            .then(|| logical.clamp(i32::MIN as f32, i32::MAX as f32) as i32)
    };
    let left = edge(bounds.origin.x.0)?;
    let top = edge(bounds.origin.y.0)?;
    let right = edge((bounds.origin.x + bounds.size.width).0)?;
    let bottom = edge((bounds.origin.y + bounds.size.height).0)?;
    Some(Bounds {
        origin: point(left, top),
        size: size(right.saturating_sub(left), bottom.saturating_sub(top)),
    })
}

pub(crate) fn native_view_frame(
    native_view: &PaintNativeView,
    scale: f32,
) -> Option<NativeViewFrame> {
    placement_of(native_view.bounds, native_view.content_mask.bounds, scale)
}

fn placement_of(
    bounds: Bounds<ScaledPixels>,
    mask: Bounds<ScaledPixels>,
    scale: f32,
) -> Option<NativeViewFrame> {
    let frame = logical_rect(bounds, scale)?;
    let visible = logical_rect(bounds.intersect(&mask), scale)?;
    if frame.size.width <= 0
        || frame.size.height <= 0
        || visible.size.width <= 0
        || visible.size.height <= 0
    {
        return None;
    }
    Some(NativeViewFrame {
        frame,
        visible,
        scale,
    })
}

struct AttachedView {
    id: NativeViewId,
    generation: u64,
    key: usize,
    parked_uncommitted: bool,
    attach_reported: bool,
    subsurface: Option<wl_subsurface::WlSubsurface>,
    placement: Option<NativeViewFrame>,
}

pub(crate) struct WaylandNativeViews {
    connection: Connection,
    parent: wl_surface::WlSurface,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    qh: QueueHandle<WaylandClientStatePtr>,
    host: Option<Rc<dyn HostLoop>>,
    views: RefCell<Vec<AttachedView>>,
    stacked: RefCell<Vec<NativeViewId>>,
    focused: Cell<Option<NativeViewId>>,
    focused_callback: Cell<Option<FocusedCallback>>,
    scale: Cell<f32>,
    synchronized: Cell<bool>,
    generations: Cell<u64>,
    keyboard_released: RefCell<Option<KeyboardReleased>>,
}

struct WaylandNativeViewAttachment {
    views: Weak<WaylandNativeViews>,
    id: NativeViewId,
    generation: u64,
}

impl Drop for WaylandNativeViewAttachment {
    fn drop(&mut self) {
        if let Some(views) = self.views.upgrade() {
            views.detach_generation(self.id, Some(self.generation));
        }
    }
}

impl WaylandNativeViews {
    pub(crate) fn new(
        connection: Connection,
        parent: wl_surface::WlSurface,
        subcompositor: Option<wl_subcompositor::WlSubcompositor>,
        qh: QueueHandle<WaylandClientStatePtr>,
        host: Option<Rc<dyn HostLoop>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            connection,
            parent,
            subcompositor,
            qh,
            host,
            views: RefCell::default(),
            stacked: RefCell::default(),
            focused: Cell::new(None),
            focused_callback: Cell::new(None),
            scale: Cell::new(1.0),
            synchronized: Cell::new(false),
            generations: Cell::new(0),
            keyboard_released: RefCell::new(None),
        })
    }

    fn window_handle(&self) -> u64 {
        self.parent.id().as_ptr() as usize as u64
    }

    pub(crate) fn set_scale(&self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            self.scale.set(scale);
        }
    }

    pub(crate) fn set_keyboard_released(&self, released: KeyboardReleased) {
        *self.keyboard_released.borrow_mut() = Some(released);
    }

    pub(crate) fn set_focused_callback(&self, callback: FocusedCallback) {
        self.focused_callback.set(Some(callback));
    }

    pub(crate) fn has_keyboard(&self) -> bool {
        self.focused.get().is_some()
    }

    pub(crate) fn focused(&self) -> Option<NativeViewId> {
        self.focused.get()
    }

    pub(crate) fn host(&self) -> Option<&Rc<dyn HostLoop>> {
        self.host.as_ref()
    }

    pub(crate) fn attach(
        self: &Rc<Self>,
        id: NativeViewId,
        view: NonNull<c_void>,
    ) -> Option<Box<dyn Any>> {
        let subcompositor = self.subcompositor.as_ref()?;
        let key = view.as_ptr() as usize;
        if self.parent.id().as_ptr() as usize == key {
            log::error!("a GPUI window can't host its own surface");
            return None;
        }
        if let Some((owner, previous_id)) = owner_of(key) {
            owner.detach(previous_id);
        }
        self.detach(id);
        let surface_id =
            unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), view.as_ptr().cast()) }
                .map_err(|_| anyhow::anyhow!("a native view on Wayland must be a wl_surface"))
                .log_err()?;
        let surface = wl_surface::WlSurface::from_id(&self.connection, surface_id)
            .map_err(|error| anyhow::anyhow!("{error:?}"))
            .log_err()?;
        let subsurface = subcompositor.get_subsurface(&surface, &self.parent, &self.qh, ());
        if self.synchronized.get() {
            subsurface.set_sync();
        } else {
            subsurface.set_desync();
        }
        subsurface.set_position(PARKED_POSITION, PARKED_POSITION);
        let generation = self.generations.get().wrapping_add(1);
        self.generations.set(generation);
        self.views.borrow_mut().push(AttachedView {
            id,
            generation,
            key,
            parked_uncommitted: true,
            attach_reported: false,
            subsurface: Some(subsurface),
            placement: None,
        });
        OWNERS.with_borrow_mut(|owners| {
            owners.insert(key, (Rc::downgrade(self), id));
        });
        self.connection.flush().log_err();
        Some(Box::new(WaylandNativeViewAttachment {
            views: Rc::downgrade(self),
            id,
            generation,
        }))
    }

    pub(crate) fn detach(&self, id: NativeViewId) {
        self.detach_generation(id, None);
    }

    fn detach_generation(&self, id: NativeViewId, generation: Option<u64>) {
        let removed = {
            let Ok(mut views) = self.views.try_borrow_mut() else {
                log::error!("a native view detached while its window was placing views");
                return;
            };
            let Some(index) = views.iter().position(|attached| {
                attached.id == id
                    && generation.is_none_or(|generation| attached.generation == generation)
            }) else {
                return;
            };
            views.remove(index)
        };
        if let Ok(mut stacked) = self.stacked.try_borrow_mut() {
            stacked.retain(|stacked| *stacked != id);
        }
        if self.focused.get() == Some(id) {
            self.set_focused(None);
            if let Ok(released) = self.keyboard_released.try_borrow()
                && let Some(released) = released.as_ref()
            {
                released();
            }
        }
        OWNERS.with_borrow_mut(|owners| {
            if owners
                .get(&removed.key)
                .is_some_and(|(owner, owned)| *owned == id && owner.as_ptr() == self as *const _)
            {
                owners.remove(&removed.key);
            }
        });
        if let Some(subsurface) = removed.subsurface {
            subsurface.destroy();
        }
        if removed.attach_reported
            && let Some(host) = &self.host
        {
            host.native_view_attached(
                self.window_handle(),
                removed.key as u64,
                removed.generation,
                false,
            );
        }
        self.connection.flush().log_err();
    }

    pub(crate) fn detach_all(&self) {
        let ids: Vec<_> = self.views.borrow().iter().map(|view| view.id).collect();
        for id in ids {
            self.detach(id);
        }
    }

    pub(crate) fn has_views(&self) -> bool {
        !self.views.borrow().is_empty()
    }

    pub(crate) fn set_synchronized(&self, synchronized: bool) -> bool {
        if self.synchronized.replace(synchronized) == synchronized {
            return false;
        }
        for attached in self.views.borrow().iter() {
            if let Some(subsurface) = &attached.subsurface {
                if synchronized {
                    subsurface.set_sync();
                } else {
                    subsurface.set_desync();
                }
            }
        }
        !self.views.borrow().is_empty()
    }

    pub(crate) fn place(&self, scene: &Scene) -> bool {
        if self.views.borrow().is_empty() {
            return false;
        }
        let scale = self.scale.get();
        let mut shown_order = Vec::new();
        let mut placements = Vec::new();
        for native_view in scene.attached_native_views() {
            if shown_order.contains(&native_view.id) {
                continue;
            }
            let known = self
                .views
                .borrow()
                .iter()
                .any(|attached| attached.id == native_view.id);
            if !known {
                continue;
            }
            if let Some(placement) = native_view_frame(native_view, scale) {
                shown_order.push(native_view.id);
                placements.push((native_view.id, placement));
            }
        }
        let mut changed = false;
        let mut to_report = Vec::new();
        for attached in self.views.borrow_mut().iter_mut() {
            let placement = placements
                .iter()
                .find(|(id, _)| *id == attached.id)
                .map(|(_, placement)| *placement);
            if std::mem::take(&mut attached.parked_uncommitted) {
                changed = true;
            }
            if attached.placement == placement {
                continue;
            }
            attached.placement = placement;
            let (x, y) = placement.map_or((PARKED_POSITION, PARKED_POSITION), |placement| {
                (placement.visible.origin.x, placement.visible.origin.y)
            });
            if let Some(subsurface) = &attached.subsurface {
                subsurface.set_position(x, y);
            }
            if let Some(placement) = placement {
                to_report.push((attached.key as u64, placement));
            }
            changed = true;
        }
        if let Some(host) = &self.host {
            let window = self.window_handle();
            for (view, placement) in to_report {
                host.place_native_view(window, view, placement);
            }
        }
        if *self.stacked.borrow() != shown_order {
            for id in shown_order.iter().rev() {
                if let Some(subsurface) = self
                    .views
                    .borrow()
                    .iter()
                    .find(|attached| attached.id == *id)
                    .and_then(|attached| attached.subsurface.clone())
                {
                    subsurface.place_above(&self.parent);
                }
            }
            *self.stacked.borrow_mut() = shown_order;
            changed = true;
        }
        changed
    }

    pub(crate) fn set_focused(&self, id: Option<NativeViewId>) {
        self.focused.set(id);
        let Some(host) = &self.host else {
            return;
        };
        let view = id.and_then(|id| {
            self.views
                .borrow()
                .iter()
                .find(|attached| attached.id == id)
                .map(|attached| attached.key as u64)
        });
        host.set_native_keyboard(self.window_handle(), view);
    }

    pub(crate) fn after_commit(&self) {
        let Some(host) = &self.host else {
            return;
        };
        let unreported: Vec<(u64, u64)> = {
            let Ok(mut views) = self.views.try_borrow_mut() else {
                return;
            };
            views
                .iter_mut()
                .filter(|attached| !attached.attach_reported && !attached.parked_uncommitted)
                .map(|attached| {
                    attached.attach_reported = true;
                    (attached.key as u64, attached.generation)
                })
                .collect()
        };
        for (view, generation) in unreported {
            host.native_view_attached(self.window_handle(), view, generation, true);
        }
    }

    pub(crate) fn cancel_pending_activation(&self) {
        if self.views.borrow().is_empty() {
            return;
        }
        if let Some(host) = &self.host {
            host.set_native_keyboard(self.window_handle(), None);
        }
    }

    pub(crate) fn notify_focused(&self, id: NativeViewId) {
        if focus_notice(self.focused.get(), id) == FocusNotice::AskEngineAgain {
            self.set_focused(Some(id));
            return;
        }
        let Some(mut callback) = self.focused_callback.take() else {
            self.focused.set(Some(id));
            return;
        };
        callback(id);
        let replaced = self.focused_callback.take();
        self.focused_callback.set(replaced.or(Some(callback)));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusNotice {
    AskEngineAgain,
    MoveFocus,
}

fn focus_notice(focused: Option<NativeViewId>, noticed: NativeViewId) -> FocusNotice {
    if focused == Some(noticed) {
        FocusNotice::AskEngineAgain
    } else {
        FocusNotice::MoveFocus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focus_notice_for_the_focused_page_asks_the_engine_for_the_keyboard_again() {
        let new_page = NativeViewId::for_test(1);
        let split_sibling = NativeViewId::for_test(2);
        assert_eq!(
            focus_notice(Some(new_page), new_page),
            FocusNotice::AskEngineAgain
        );
        assert_eq!(
            focus_notice(Some(new_page), split_sibling),
            FocusNotice::MoveFocus
        );
        assert_eq!(focus_notice(None, new_page), FocusNotice::MoveFocus);
    }

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(width), ScaledPixels(height)),
        }
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Bounds<i32> {
        Bounds {
            origin: point(x, y),
            size: size(width, height),
        }
    }

    fn view(
        page: Bounds<ScaledPixels>,
        mask: Bounds<ScaledPixels>,
    ) -> (Bounds<ScaledPixels>, Bounds<ScaledPixels>) {
        (page, mask)
    }

    fn native_view_frame(
        (page, mask): (Bounds<ScaledPixels>, Bounds<ScaledPixels>),
        scale: f32,
    ) -> Option<NativeViewFrame> {
        placement_of(page, mask, scale)
    }

    #[test]
    fn a_page_inside_its_mask_is_placed_whole_at_its_logical_frame() {
        let placed = native_view_frame(
            view(
                bounds(200.0, 100.0, 1600.0, 1200.0),
                bounds(0.0, 0.0, 4000.0, 4000.0),
            ),
            2.0,
        )
        .unwrap();
        let whole = rect(100, 50, 800, 600);
        assert_eq!(placed.frame, whole);
        assert_eq!(placed.visible, whole);
    }

    #[test]
    fn a_page_cut_by_its_mask_shows_only_the_overlap() {
        let placed = native_view_frame(
            view(
                bounds(0.0, 0.0, 800.0, 600.0),
                bounds(100.0, 50.0, 300.0, 1000.0),
            ),
            1.0,
        )
        .unwrap();
        assert_eq!(placed.frame, rect(0, 0, 800, 600));
        assert_eq!(placed.visible, rect(100, 50, 300, 550));
    }

    #[test]
    fn a_page_outside_its_mask_or_with_no_size_is_parked() {
        assert!(
            native_view_frame(
                view(
                    bounds(0.0, 0.0, 800.0, 600.0),
                    bounds(900.0, 0.0, 100.0, 100.0)
                ),
                1.0
            )
            .is_none()
        );
        assert!(
            native_view_frame(
                view(bounds(0.0, 0.0, 0.4, 600.0), bounds(0.0, 0.0, 100.0, 100.0)),
                1.0
            )
            .is_none()
        );
    }

    #[test]
    fn edges_round_once_so_a_fractional_scale_never_opens_a_gap() {
        let left = logical_rect(bounds(0.0, 0.0, 301.0, 10.0), 1.25).unwrap();
        let right = logical_rect(bounds(301.0, 0.0, 300.0, 10.0), 1.25).unwrap();
        assert_eq!(left.origin.x + left.size.width, right.origin.x);
        assert_eq!(
            logical_rect(bounds(0.0, 0.0, 10.0, 10.0), 0.0)
                .unwrap()
                .size
                .width,
            10
        );
        assert!(logical_rect(bounds(f32::NAN, 0.0, 10.0, 10.0), 1.0).is_none());
    }
}
