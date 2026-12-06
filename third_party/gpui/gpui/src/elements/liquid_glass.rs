use crate::{
    AnyElement, App, Bounds, Corners, Div, DivFrameState, Edges, Element, ElementId,
    GlobalElementId, Hitbox, InspectorElementId, InteractiveElement, Interactivity, LayoutId,
    LiquidGlassStyle, PaintLiquidGlass, ParentElement, Pixels, Position, Rgba, Size, Stateful,
    Style, StyleRefinement, Styled, Window, div, px,
};
use std::{cell::Cell, rc::Rc};

#[allow(missing_docs)]
#[track_caller]
pub fn liquid_glass() -> LiquidGlass {
    let look = Rc::new(Cell::new(GlassLook::default()));
    LiquidGlass {
        div: div().child(GlassLayer(look.clone())),
        look,
    }
}

#[allow(missing_docs)]
pub struct LiquidGlass {
    div: Div,
    look: Rc<Cell<GlassLook>>,
}

#[derive(Clone, Copy, Default)]
struct GlassLook {
    tint: Option<Rgba>,
    style: LiquidGlassStyle,
    group_id: Option<u64>,
    alpha: Option<f32>,
    triangle: Option<[[f32; 2]; 3]>,
    frame: Option<GlassFrame>,
}

#[derive(Clone, Copy)]
struct GlassFrame {
    id: Option<u64>,
    bounds: Bounds<Pixels>,
    corner_radius: Pixels,
}

#[allow(missing_docs)]
impl LiquidGlass {
    pub fn tint(self, tint: impl Into<Rgba>) -> Self {
        let tint = tint.into();
        self.update(|look| look.tint = Some(tint))
    }

    pub fn style(self, style: LiquidGlassStyle) -> Self {
        self.update(|look| look.style = style)
    }

    pub fn group_id(self, group_id: u64) -> Self {
        self.update(|look| look.group_id = Some(group_id))
    }

    /// Sets the alpha of the native glass view, from 0 to 1, on top of the element's opacity.
    pub fn alpha(self, alpha: f32) -> Self {
        self.update(|look| look.alpha = Some(alpha))
    }

    pub fn corner_radius(self, corner_radius: impl Into<Pixels>) -> Self {
        self.rounded(corner_radius.into())
    }

    /// Shows the glass only inside a triangle, its corners given in the unit
    /// space of the element's bounds. Corner radii are ignored.
    pub fn triangle(self, corners: [[f32; 2]; 3]) -> Self {
        self.update(|look| look.triangle = Some(corners))
    }

    fn update(self, change: impl FnOnce(&mut GlassLook)) -> Self {
        let mut look = self.look.get();
        change(&mut look);
        self.look.set(look);
        self
    }

    fn corner_radius_for(&mut self, size: Size<Pixels>, rem_size: Pixels) -> Pixels {
        let radii = &Styled::style(&mut self.div).corner_radii;
        let corners = Corners {
            top_left: radii.top_left.unwrap_or_default(),
            top_right: radii.top_right.unwrap_or_default(),
            bottom_right: radii.bottom_right.unwrap_or_default(),
            bottom_left: radii.bottom_left.unwrap_or_default(),
        }
        .to_pixels(rem_size)
        .clamp_radii_for_quad_size(size);
        corners
            .top_left
            .max(corners.top_right)
            .max(corners.bottom_right)
            .max(corners.bottom_left)
    }
}

#[allow(missing_docs)]
impl Stateful<LiquidGlass> {
    pub fn tint(mut self, tint: impl Into<Rgba>) -> Self {
        self.element = self.element.tint(tint);
        self
    }

    pub fn style(mut self, style: LiquidGlassStyle) -> Self {
        self.element = self.element.style(style);
        self
    }

    pub fn group_id(mut self, group_id: u64) -> Self {
        self.element = self.element.group_id(group_id);
        self
    }

    /// Sets the alpha of the native glass view, from 0 to 1, on top of the element's opacity.
    pub fn alpha(mut self, alpha: f32) -> Self {
        self.element = self.element.alpha(alpha);
        self
    }

    pub fn corner_radius(mut self, corner_radius: impl Into<Pixels>) -> Self {
        self.element = self.element.corner_radius(corner_radius);
        self
    }

    /// Shows the glass only inside a triangle, its corners given in the unit
    /// space of the element's bounds. Corner radii are ignored.
    pub fn triangle(mut self, corners: [[f32; 2]; 3]) -> Self {
        self.element = self.element.triangle(corners);
        self
    }
}

impl Styled for LiquidGlass {
    fn style(&mut self) -> &mut StyleRefinement {
        Styled::style(&mut self.div)
    }
}

impl ParentElement for LiquidGlass {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.div.extend(elements);
    }
}

impl InteractiveElement for LiquidGlass {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.div.interactivity()
    }
}

impl Element for LiquidGlass {
    type RequestLayoutState = DivFrameState;
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.div)
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        self.div.source_location()
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        self.div.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        self.div.write_a11y_info(node);
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut crate::A11ySubtreeBuilder,
    ) {
        self.div.a11y_synthetic_children(prepaint, builder);
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.div.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.div
            .prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let corner_radius = self.corner_radius_for(bounds.size, window.current_rem_size());
        let frame = GlassFrame {
            id: id.map(GlobalElementId::path_hash),
            bounds,
            corner_radius,
        };
        let mut look = self.look.get();
        look.frame = Some(frame);
        self.look.set(look);
        self.div.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }
}

struct GlassLayer(Rc<Cell<GlassLook>>);

impl Element for GlassLayer {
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
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let look = self.0.get();
        if let Some(frame) = look.frame {
            window.paint_liquid_glass(PaintLiquidGlass {
                id: frame.id,
                bounds: frame.bounds,
                corner_radius: frame.corner_radius,
                tint: look.tint,
                style: look.style,
                group_id: look.group_id,
                alpha: look.alpha.unwrap_or(1.),
                triangle: look.triangle,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BackdropLayerSpec, Context, IntoElement, NativeView, Render, RequestFrameOptions,
        ScaledPixels, TestAppContext, WindowBackgroundAppearance, WindowHandle, point, prelude::*,
        rgb, rgba, size,
    };
    use std::ptr::NonNull;

    struct GlassView {
        opacity: f32,
        alpha: Option<f32>,
    }

    impl Render for GlassView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let tile = liquid_glass()
                .absolute()
                .left(px(10.))
                .top(px(20.))
                .w(px(100.))
                .h(px(50.))
                .rounded(px(12.))
                .tint(rgba(0x33669980))
                .style(LiquidGlassStyle::Clear)
                .group_id(9)
                .child(div().size(px(10.)).bg(rgb(0xff0000)));
            div()
                .size_full()
                .opacity(self.opacity)
                .child(match self.alpha {
                    Some(alpha) => tile.alpha(alpha),
                    None => tile,
                })
                .child(
                    liquid_glass()
                        .id("named")
                        .absolute()
                        .left(px(200.))
                        .top(px(0.))
                        .size(px(40.))
                        .corner_radius(px(500.)),
                )
        }
    }

    fn open(cx: &mut TestAppContext, composites: bool) -> WindowHandle<GlassView> {
        let window = cx.add_window(|_, _| GlassView {
            opacity: 1.,
            alpha: None,
        });
        let platform_window = cx.test_window(window.into());
        platform_window.set_composites_liquid_glass(composites);
        window
            .update(cx, |_, window, _| {
                window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        window
    }

    fn regions(
        cx: &mut TestAppContext,
        window: WindowHandle<GlassView>,
    ) -> Vec<crate::LiquidGlassRegion> {
        window
            .update(cx, |_, window, _| {
                window.rendered_frame.scene.liquid_glass_regions.clone()
            })
            .unwrap()
    }

    fn scaled(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(width), ScaledPixels(height)),
        }
    }

    #[crate::test]
    fn liquid_glass_paints_frosted_glass_where_the_window_cannot_composite_it(
        cx: &mut TestAppContext,
    ) {
        let window = open(cx, false);
        window
            .update(cx, |_, window, _| {
                assert!(!window.composites_liquid_glass());
                assert!(!window.liquid_glass_available());
                let scene = &window.rendered_frame.scene;
                assert!(scene.liquid_glass_regions.is_empty());
                assert!(scene.native_views.is_empty());
                assert!(scene.quads.len() >= 3);
                assert_eq!(scene.paths.len(), 2);
                assert_eq!(scene.shadows.len(), 2);
            })
            .unwrap();
    }

    #[crate::test]
    fn liquid_glass_records_native_regions_beneath_its_children(cx: &mut TestAppContext) {
        let window = open(cx, true);
        let regions = regions(cx, window);
        assert_eq!(regions.len(), 2);
        let tile = regions[0];
        assert_eq!(tile.bounds, scaled(20., 40., 200., 100.));
        assert_eq!(tile.corner_radius, ScaledPixels(24.));
        assert_eq!(tile.tint, Some(rgba(0x33669980)));
        assert_eq!(tile.style, LiquidGlassStyle::Clear);
        assert_eq!(tile.group_id, Some(9));
        assert_ne!(tile.id & (1 << 63), 0);

        let named = regions[1];
        assert_eq!(named.bounds, scaled(400., 0., 80., 80.));
        assert_eq!(named.corner_radius, ScaledPixels(40.));
        assert_eq!(named.id & (1 << 63), 0);

        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                assert!(scene.quads.iter().all(|quad| quad.order > tile.order));
                assert!(scene.paths.is_empty());
                assert_eq!(scene.attached_native_views().count(), 0);
            })
            .unwrap();
    }

    #[crate::test]
    fn fading_liquid_glass_stays_native_and_fades_by_alpha(cx: &mut TestAppContext) {
        let window = open(cx, true);
        let opaque = regions(cx, window);
        assert_eq!(opaque.len(), 2);
        for opacity in [0.01, 0.5, 1.] {
            window
                .update(cx, |view, _, cx| {
                    view.opacity = opacity;
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            let faded = regions(cx, window);
            assert_eq!(
                faded.iter().map(|region| region.id).collect::<Vec<_>>(),
                opaque.iter().map(|region| region.id).collect::<Vec<_>>(),
                "at opacity {opacity}"
            );
            for (faded, opaque) in faded.iter().zip(&opaque) {
                assert!(
                    (faded.alpha - opacity * opaque.alpha).abs() < 1e-6,
                    "at opacity {opacity}: {} for {}",
                    faded.alpha,
                    opaque.alpha
                );
            }
            window
                .update(cx, |_, window, _| {
                    let scene = &window.rendered_frame.scene;
                    assert!(scene.paths.is_empty(), "at opacity {opacity}");
                    assert!(!scene.native_views.is_empty(), "at opacity {opacity}");
                    for cutout in &scene.native_views {
                        assert!(
                            faded
                                .iter()
                                .any(|region| (region.alpha - cutout.opacity).abs() < 1e-6),
                            "at opacity {opacity}: a cutout erases {} of the content beneath it",
                            cutout.opacity
                        );
                    }
                })
                .unwrap();
        }
    }

    #[crate::test]
    fn native_glass_alpha_reaches_the_platform_as_real_glass(cx: &mut TestAppContext) {
        let window = open(cx, true);
        let platform_window = cx.test_window(window.into());
        let set_look = |cx: &mut TestAppContext, opacity: f32, alpha: Option<f32>| {
            window
                .update(cx, |view, _, cx| {
                    view.opacity = opacity;
                    view.alpha = alpha;
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
        };
        let alphas = |cx: &mut TestAppContext| {
            platform_window.simulate_frame_request(RequestFrameOptions {
                require_presentation: true,
                ..RequestFrameOptions::default()
            });
            let regions = regions(cx, window);
            assert_eq!(regions, platform_window.liquid_glass());
            regions
                .iter()
                .map(|region| region.alpha)
                .collect::<Vec<_>>()
        };
        let opaque = regions(cx, window);
        assert_eq!(alphas(cx), [1., 1.]);

        set_look(cx, 1., Some(0.5));
        assert_eq!(alphas(cx), [0.5, 1.]);
        let faint = regions(cx, window);
        assert_eq!(
            faint
                .iter()
                .map(|region| (region.id, region.bounds, region.group_id))
                .collect::<Vec<_>>(),
            opaque
                .iter()
                .map(|region| (region.id, region.bounds, region.group_id))
                .collect::<Vec<_>>()
        );
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                assert!(scene.paths.is_empty());
                assert!(!scene.native_views.is_empty());
            })
            .unwrap();

        set_look(cx, 1., Some(4.));
        assert_eq!(alphas(cx), [1., 1.]);
        set_look(cx, 1., Some(f32::NAN));
        assert_eq!(alphas(cx), [1., 1.]);
        set_look(cx, 1., Some(-1.));
        assert_eq!(alphas(cx), [1.]);

        set_look(cx, 0.5, Some(0.5));
        assert_eq!(alphas(cx), [0.25, 0.5]);
        window
            .update(cx, |_, window, _| {
                assert!(window.rendered_frame.scene.paths.is_empty());
            })
            .unwrap();

        set_look(cx, 1., None);
        assert_eq!(regions(cx, window), opaque);
    }

    #[crate::test]
    fn opaque_windows_paint_frosted_glass_even_when_the_platform_composites(
        cx: &mut TestAppContext,
    ) {
        let window = open(cx, true);
        window
            .update(cx, |_, window, _| {
                window.set_background_appearance(WindowBackgroundAppearance::Opaque);
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        assert!(regions(cx, window).is_empty());
    }

    struct ClippedGlassView {
        opacity: f32,
    }

    impl Render for ClippedGlassView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let favicon = std::sync::Arc::new(crate::RenderImage::new([image::Frame::new(
                image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255])),
            )]));
            div().size_full().child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .size(px(100.))
                    .overflow_hidden()
                    .opacity(self.opacity)
                    .child(
                        liquid_glass()
                            .absolute()
                            .left(px(60.))
                            .top(px(10.))
                            .w(px(80.))
                            .h(px(40.))
                            .rounded(px(8.))
                            .group_id(9)
                            .child(crate::img(favicon).w(px(80.)).h(px(40.))),
                    ),
            )
        }
    }

    #[crate::test]
    fn liquid_glass_and_what_is_painted_above_it_are_clipped_by_the_parent(
        cx: &mut TestAppContext,
    ) {
        for (composites, opacity) in [(true, 1.), (false, 1.), (true, 0.5)] {
            let window = cx.add_window(|_, _| ClippedGlassView { opacity });
            cx.test_window(window.into())
                .set_composites_liquid_glass(composites);
            window
                .update(cx, |_, window, _| {
                    window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                    window.refresh();
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |_, window, _| {
                    let scale = window.scale_factor();
                    let parent = scaled(0., 0., 100. * scale, 100. * scale);
                    let inside = |mask: &Bounds<ScaledPixels>| {
                        mask.intersect(&parent) == *mask && !mask.is_empty()
                    };
                    let scene = &window.rendered_frame.scene;
                    if composites {
                        assert_eq!(scene.liquid_glass_regions.len(), 1);
                        let region = scene.liquid_glass_regions[0];
                        assert_eq!(region.alpha, opacity);
                        assert!(inside(&region.content_mask));
                        assert!(region.is_clipped());
                        assert_eq!(
                            region.visible_bounds(),
                            scaled(60. * scale, 10. * scale, 40. * scale, 40. * scale)
                        );
                        assert!(
                            scene
                                .native_views
                                .iter()
                                .all(|cutout| inside(&cutout.content_mask.bounds))
                        );
                    } else {
                        assert!(scene.liquid_glass_regions.is_empty());
                        assert!(!scene.quads.is_empty());
                        assert!(!scene.paths.is_empty());
                    }
                    assert_eq!(scene.polychrome_sprites.len(), 1);
                    let primitives = scene
                        .quads
                        .iter()
                        .cloned()
                        .map(crate::Primitive::from)
                        .chain(scene.shadows.iter().cloned().map(crate::Primitive::from))
                        .chain(scene.paths.iter().cloned().map(crate::Primitive::from))
                        .chain(
                            scene
                                .polychrome_sprites
                                .iter()
                                .cloned()
                                .map(crate::Primitive::from),
                        );
                    let masks = primitives
                        .map(|primitive| primitive.content_mask().bounds)
                        .collect::<Vec<_>>();
                    assert!(masks.iter().all(inside), "{masks:?}");
                })
                .unwrap();
        }
    }

    #[crate::test]
    fn window_forwards_backdrop_and_native_view_corners_to_the_platform(cx: &mut TestAppContext) {
        let window = open(cx, true);
        let platform_window = cx.test_window(window.into());
        let id = window
            .update(cx, |_, window, cx| {
                window.set_backdrop_layer(Some(BackdropLayerSpec {
                    grain_intensity: 4.,
                    ..BackdropLayerSpec::default()
                }));
                let view = unsafe { NativeView::new(NonNull::dangling(), window, cx) }.unwrap();
                window.set_native_view_corner_radius(
                    &view,
                    crate::Corners {
                        top_left: px(0.),
                        top_right: px(0.),
                        bottom_right: px(10.),
                        bottom_left: px(-3.),
                    },
                );
                view.id()
            })
            .unwrap();
        assert_eq!(
            platform_window
                .backdrop_layer()
                .map(|spec| spec.grain_intensity),
            Some(1.)
        );
        assert_eq!(
            platform_window.native_view_corner_radius(id),
            Some(crate::Corners {
                top_left: px(0.),
                top_right: px(0.),
                bottom_right: px(10.),
                bottom_left: px(0.),
            })
        );
        window
            .update(cx, |_, window, _| window.set_backdrop_layer(None))
            .unwrap();
        assert_eq!(platform_window.backdrop_layer(), None);
    }

    struct TransformedRegions {
        scale: f32,
        rotation: f32,
        clip_right: Option<Pixels>,
    }

    impl Render for TransformedRegions {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (scale, rotation, clip_right) = (self.scale, self.rotation, self.clip_right);
            div().size_full().child(crate::canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let paint = |window: &mut Window| {
                        window.with_transform(
                            point(px(0.), px(0.)),
                            scale,
                            crate::radians(rotation),
                            |window| {
                                window.paint_liquid_glass(PaintLiquidGlass {
                                    id: Some(1),
                                    bounds: Bounds {
                                        origin: point(px(100.), px(100.)),
                                        size: size(px(200.), px(100.)),
                                    },
                                    corner_radius: px(20.),
                                    tint: None,
                                    style: LiquidGlassStyle::Regular,
                                    group_id: None,
                                    alpha: 1.,
                                    triangle: None,
                                });
                                window.paint_visual_effect(crate::PaintVisualEffect {
                                    id: Some(2),
                                    bounds: Bounds {
                                        origin: point(px(300.), px(20.)),
                                        size: size(px(100.), px(60.)),
                                    },
                                    corner_radii: Corners::all(px(10.)),
                                    ..Default::default()
                                });
                            },
                        )
                    };
                    match clip_right {
                        Some(right) => window.with_content_mask(
                            Some(crate::ContentMask {
                                bounds: Bounds {
                                    origin: point(px(0.), px(0.)),
                                    size: size(right, px(600.)),
                                },
                            }),
                            paint,
                        ),
                        None => paint(window),
                    }
                },
            ))
        }
    }

    fn transformed_regions(
        cx: &mut TestAppContext,
        view: TransformedRegions,
    ) -> (
        f32,
        Vec<crate::LiquidGlassRegion>,
        Vec<crate::VisualEffectRegion>,
        Vec<crate::PaintNativeView>,
    ) {
        let window = cx.add_window(|_, _| view);
        let platform_window = cx.test_window(window.into());
        platform_window.set_composites_liquid_glass(true);
        platform_window.set_composites_visual_effects(true);
        window
            .update(cx, |_, window, _| {
                window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                (
                    window.scale_factor(),
                    scene.liquid_glass_regions.clone(),
                    scene.visual_effect_regions.clone(),
                    scene.native_views.clone(),
                )
            })
            .unwrap()
    }

    fn composited_scene(
        cx: &mut TestAppContext,
        paint: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
    ) -> (
        Vec<crate::LiquidGlassRegion>,
        Vec<crate::VisualEffectRegion>,
        usize,
    ) {
        struct Painted(std::rc::Rc<dyn Fn(Bounds<Pixels>, &mut Window)>);
        impl Render for Painted {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let paint = self.0.clone();
                div().size_full().child(crate::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint(bounds, window),
                ))
            }
        }
        let paint = std::rc::Rc::new(paint);
        let window = cx.add_window(move |_, _| Painted(paint.clone()));
        let platform_window = cx.test_window(window.into());
        platform_window.set_composites_liquid_glass(true);
        platform_window.set_composites_visual_effects(true);
        window
            .update(cx, |_, window, _| {
                window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                (
                    scene.liquid_glass_regions.clone(),
                    scene.visual_effect_regions.clone(),
                    scene.quads.len(),
                )
            })
            .unwrap()
    }

    fn glass_at(id: u64, left: f32, right: f32, alpha: f32) -> PaintLiquidGlass {
        PaintLiquidGlass {
            id: Some(id),
            bounds: Bounds {
                origin: point(px(left), px(0.)),
                size: size(px(right - left), px(100.)),
            },
            corner_radius: px(0.),
            tint: None,
            style: LiquidGlassStyle::Regular,
            group_id: None,
            alpha,
            triangle: None,
        }
    }

    #[crate::test]
    fn a_fading_glass_partly_over_another_material_is_painted_as_frost(cx: &mut TestAppContext) {
        let (glass, effects, quads) = composited_scene(cx, |_, window| {
            window.paint_quad(crate::fill(
                Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(400.), px(100.)),
                },
                rgb(0x202020),
            ));
            window.paint_visual_effect(crate::PaintVisualEffect {
                id: Some(1),
                bounds: Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(80.), px(100.)),
                },
                ..Default::default()
            });
            window.paint_liquid_glass(glass_at(2, 60., 160., 0.5));
        });
        assert_eq!(effects.len(), 1);
        assert!(glass.is_empty(), "{glass:?}");
        assert!(quads > 1, "the frost is painted instead");
    }

    struct FadedCard {
        native: Vec<u64>,
        group_quads: Vec<Bounds<ScaledPixels>>,
        scale: f32,
    }

    impl FadedCard {
        fn frosted(&self, glass: &PaintLiquidGlass) -> bool {
            let area = glass.bounds.scale(self.scale);
            self.group_quads.iter().any(|quad| *quad == area)
        }
    }

    fn faded_card(
        cx: &mut TestAppContext,
        paint: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
    ) -> FadedCard {
        struct Painted(std::rc::Rc<dyn Fn(Bounds<Pixels>, &mut Window)>);
        impl Render for Painted {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let paint = self.0.clone();
                div().size_full().child(crate::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint(bounds, window),
                ))
            }
        }
        let paint = std::rc::Rc::new(paint);
        let window = cx.add_window(move |_, _| Painted(paint.clone()));
        let platform_window = cx.test_window(window.into());
        platform_window.set_composites_liquid_glass(true);
        platform_window.set_composites_visual_effects(true);
        window
            .update(cx, |_, window, _| {
                window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                FadedCard {
                    native: scene
                        .liquid_glass_regions
                        .iter()
                        .map(|region| region.id)
                        .collect(),
                    group_quads: scene
                        .groups
                        .iter()
                        .flat_map(|group| {
                            group
                                .content
                                .borrow()
                                .quads
                                .iter()
                                .map(|quad| quad.bounds)
                                .collect::<Vec<_>>()
                        })
                        .collect(),
                    scale: window.scale_factor(),
                }
            })
            .unwrap()
    }

    fn card_fill(window: &mut Window) {
        window.paint_quad(crate::fill(
            Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(400.), px(100.)),
            },
            rgb(0x262626),
        ));
    }

    #[crate::test]
    fn a_glass_on_a_card_fading_as_one_group_stays_native_from_the_first_frame(
        cx: &mut TestAppContext,
    ) {
        let tiles = [glass_at(1, 20., 180., 0.5), glass_at(2, 200., 380., 1.)];
        let card = move |opacity: f32| {
            move |_: Bounds<Pixels>, window: &mut Window| {
                window.with_opacity(Some(opacity), true, |window| {
                    card_fill(window);
                    for tile in tiles {
                        window.paint_liquid_glass(tile);
                    }
                });
            }
        };
        for opacity in [0.05, 0.5, 0.95, 1.] {
            let faded = faded_card(cx, card(opacity));
            let mut native = faded.native.clone();
            native.sort();
            assert_eq!(native, [1, 2], "at {opacity}");
            for tile in &tiles {
                assert!(
                    !faded.frosted(tile),
                    "glass {:?} never turns to frost at {opacity}: {:?}",
                    tile.id,
                    faded.group_quads
                );
            }
        }
    }

    struct ImplicitPanes {
        opacity: f32,
    }

    impl Render for ImplicitPanes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opacity = self.opacity;
            div().size_full().child(crate::canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.with_opacity(Some(opacity), true, |window| {
                        window.paint_quad(crate::fill(
                            Bounds {
                                origin: point(px(0.), px(0.)),
                                size: size(px(200.), px(100.)),
                            },
                            crate::rgba(0x26262680),
                        ));
                        for (left, right) in [(20., 180.), (220., 380.)] {
                            window.paint_liquid_glass(PaintLiquidGlass {
                                id: None,
                                ..glass_at(0, left, right, 1.)
                            });
                        }
                    });
                },
            ))
        }
    }

    #[crate::test]
    fn an_implicit_glass_keeps_its_id_while_an_earlier_one_is_frost(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| ImplicitPanes { opacity: 1. });
        let platform_window = cx.test_window(window.into());
        platform_window.set_composites_liquid_glass(true);
        platform_window.set_composites_visual_effects(true);
        let ids = |cx: &mut TestAppContext, opacity: f32| {
            window
                .update(cx, |view, window, cx| {
                    view.opacity = opacity;
                    window.set_background_appearance(WindowBackgroundAppearance::LiquidGlass);
                    window.refresh();
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |_, window, _| {
                    window
                        .rendered_frame
                        .scene
                        .liquid_glass_regions
                        .iter()
                        .map(|region| region.id)
                        .collect::<Vec<_>>()
                })
                .unwrap()
        };
        let settled = ids(cx, 1.);
        let fading = ids(cx, 0.5);
        assert_eq!(settled.len(), 2);
        assert_eq!(fading, [settled[1]]);
    }

    #[crate::test]
    fn a_rotated_glass_turns_to_frost_where_its_native_view_sits(cx: &mut TestAppContext) {
        let tile = PaintLiquidGlass {
            bounds: Bounds {
                origin: point(px(120.), px(100.)),
                size: size(px(20.), px(10.)),
            },
            ..glass_at(1, 0., 1., 1.)
        };
        let fading = faded_card(cx, move |_, window| {
            window.with_opacity(Some(0.5), true, |window| {
                window.paint_quad(crate::fill(
                    Bounds {
                        origin: point(px(0.), px(0.)),
                        size: size(px(400.), px(400.)),
                    },
                    crate::rgba(0x26262680),
                ));
                window.with_transform(
                    point(px(100.), px(100.)),
                    1.,
                    crate::radians(std::f32::consts::FRAC_PI_2),
                    |window| window.paint_liquid_glass(tile),
                );
            });
        });
        assert!(fading.native.is_empty(), "{:?}", fading.native);
        assert!(fading.frosted(&tile), "{:?}", fading.group_quads);
    }

    #[crate::test]
    fn a_rotated_translucent_glass_turns_to_frost_where_its_native_view_sits(
        cx: &mut TestAppContext,
    ) {
        let tile = PaintLiquidGlass {
            bounds: Bounds {
                origin: point(px(120.), px(100.)),
                size: size(px(20.), px(10.)),
            },
            ..glass_at(1, 0., 1., 0.5)
        };
        let fading = faded_card(cx, move |_, window| {
            window.with_opacity(Some(0.5), true, |window| {
                window.paint_quad(crate::fill(
                    Bounds {
                        origin: point(px(0.), px(0.)),
                        size: size(px(400.), px(400.)),
                    },
                    crate::rgba(0x26262680),
                ));
                window.with_transform(
                    point(px(100.), px(100.)),
                    1.,
                    crate::radians(std::f32::consts::FRAC_PI_2),
                    |window| window.paint_liquid_glass(tile),
                );
            });
        });
        assert!(fading.native.is_empty(), "{:?}", fading.native);
        assert!(fading.frosted(&tile), "{:?}", fading.group_quads);
    }

    #[crate::test]
    fn a_rotated_glass_over_part_of_a_material_keeps_its_rotated_fallback(cx: &mut TestAppContext) {
        let tile = PaintLiquidGlass {
            bounds: Bounds {
                origin: point(px(60.), px(0.)),
                size: size(px(100.), px(40.)),
            },
            ..glass_at(2, 0., 1., 0.5)
        };
        let fading = faded_card(cx, move |_, window| {
            window.paint_quad(crate::fill(
                Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(400.), px(200.)),
                },
                rgb(0x202020),
            ));
            window.paint_visual_effect(crate::PaintVisualEffect {
                id: Some(1),
                bounds: Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(80.), px(200.)),
                },
                ..Default::default()
            });
            window.with_opacity(Some(0.5), true, |window| {
                window.with_transform(
                    point(px(110.), px(50.)),
                    1.,
                    crate::radians(std::f32::consts::FRAC_PI_2),
                    |window| window.paint_liquid_glass(tile),
                );
            });
        });
        assert!(fading.native.is_empty(), "{:?}", fading.native);
        assert!(!fading.frosted(&tile), "{:?}", fading.group_quads);
    }

    #[crate::test]
    fn paint_a_fading_glass_cannot_see_leaves_it_native(cx: &mut TestAppContext) {
        let tile = PaintLiquidGlass {
            corner_radius: px(20.),
            ..glass_at(1, 100., 200., 1.)
        };
        let fading = faded_card(cx, move |_, window| {
            window.with_opacity(Some(0.5), true, |window| {
                window.paint_quad(crate::fill(
                    Bounds {
                        origin: point(px(100.), px(0.)),
                        size: size(px(4.), px(4.)),
                    },
                    rgb(0x262626),
                ));
                let mut clear = crate::PathBuilder::fill();
                clear.move_to(point(px(100.), px(0.)));
                clear.line_to(point(px(200.), px(0.)));
                clear.line_to(point(px(200.), px(100.)));
                clear.close();
                if let Ok(clear) = clear.build() {
                    window.paint_path(clear, rgba(0x00000000));
                }
                window.paint_liquid_glass(tile);
            });
        });
        assert_eq!(fading.native, [1]);
        assert!(!fading.frosted(&tile));
    }

    #[crate::test]
    fn a_glass_fading_with_its_element_stays_native_over_any_underlay(cx: &mut TestAppContext) {
        let (glass, effects, _) = composited_scene(cx, |_, window| {
            let at = |left: f32, right: f32| Bounds {
                origin: point(px(left), px(0.)),
                size: size(px(right - left), px(100.)),
            };
            window.paint_quad(crate::fill(at(0., 400.), rgb(0x202020)));
            window.paint_liquid_glass(glass_at(1, 0., 80., 1.));
            window.with_element_opacity(Some(0.5), |window| {
                window.paint_liquid_glass(glass_at(2, 60., 160., 1.));
                window.paint_visual_effect(crate::PaintVisualEffect {
                    id: Some(3),
                    bounds: at(40., 200.),
                    ..Default::default()
                });
            });
        });
        let faded = glass.iter().find(|region| region.id == 2);
        assert_eq!(faded.map(|region| region.alpha), Some(0.5), "{glass:?}");
        assert_eq!(
            effects
                .iter()
                .map(|region| (region.id, region.alpha))
                .collect::<Vec<_>>(),
            [(3, 0.5)]
        );
    }

    #[crate::test]
    fn a_fading_glass_stays_native_where_one_alpha_composites_it_exactly(cx: &mut TestAppContext) {
        let (glass, _, _) = composited_scene(cx, |_, window| {
            let at = |left: f32, right: f32| Bounds {
                origin: point(px(left), px(0.)),
                size: size(px(right - left), px(100.)),
            };
            window.paint_quad(crate::fill(at(0., 600.), rgb(0x202020)));
            window.paint_visual_effect(crate::PaintVisualEffect {
                id: Some(1),
                bounds: at(0., 80.),
                ..Default::default()
            });
            window.paint_quad(crate::fill(at(0., 80.), rgb(0x404040)));
            window.paint_liquid_glass(glass_at(2, 10., 70., 0.5));
            window.paint_liquid_glass(glass_at(3, 200., 300., 0.5));
            window.paint_liquid_glass(glass_at(4, 220., 280., 0.5));
            window.paint_liquid_glass(glass_at(5, 250., 400., 1.));
        });
        let mut ids = glass.iter().map(|region| region.id).collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, [2, 3, 4, 5]);
    }

    #[crate::test]
    fn a_transformed_empty_clip_stays_empty(cx: &mut TestAppContext) {
        let (glass, effects, _) = composited_scene(cx, |_, window| {
            window.with_scale(point(px(0.), px(0.)), 0.503, |window| {
                let empty = Bounds::new(point(px(101.), px(101.)), size(px(0.), px(0.)));
                window.with_content_mask(Some(crate::ContentMask { bounds: empty }), |window| {
                    let glass = glass_at(1, 0., 400., 1.);
                    window.paint_liquid_glass(PaintLiquidGlass {
                        bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(400.))),
                        ..glass
                    });
                    window.paint_visual_effect(crate::PaintVisualEffect {
                        id: Some(2),
                        bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(400.))),
                        ..Default::default()
                    });
                });
            });
        });
        assert!(
            glass.is_empty() && effects.is_empty(),
            "glass {glass:?}, effects {effects:?}"
        );
    }

    #[crate::test]
    fn scaled_native_regions_follow_the_paint_transform(cx: &mut TestAppContext) {
        let (s, glass, effect, cutouts) = transformed_regions(
            cx,
            TransformedRegions {
                scale: 0.5,
                rotation: 0.,
                clip_right: None,
            },
        );
        let (glass, effect) = (glass[0], &effect[0]);
        assert_eq!(glass.bounds, scaled(50. * s, 50. * s, 100. * s, 50. * s));
        assert_eq!(glass.corner_radius, ScaledPixels(10. * s));
        assert!(!glass.is_clipped());
        assert_eq!(effect.bounds, scaled(150. * s, 10. * s, 50. * s, 30. * s));
        assert_eq!(effect.corner_radii, Corners::all(ScaledPixels(5. * s)));
        assert!(!effect.is_clipped());
        let covered = cutouts
            .iter()
            .filter(|cutout| cutout.bounds.intersects(&glass.bounds))
            .map(|cutout| cutout.bounds)
            .reduce(|a, b| a.union(&b))
            .unwrap();
        assert_eq!(covered, glass.bounds);
    }

    #[crate::test]
    fn scaled_native_regions_are_clipped_where_the_transform_began(cx: &mut TestAppContext) {
        let (s, glass, effect, _) = transformed_regions(
            cx,
            TransformedRegions {
                scale: 0.5,
                rotation: 0.,
                clip_right: Some(px(120.)),
            },
        );
        assert_eq!(glass.len(), 1);
        assert_eq!(glass[0].bounds, scaled(50. * s, 50. * s, 100. * s, 50. * s));
        assert_eq!(
            glass[0].visible_bounds(),
            scaled(50. * s, 50. * s, 70. * s, 50. * s)
        );
        assert!(
            effect.is_empty(),
            "the scaled material lies right of the clip"
        );

        let (s, _, effect, _) = transformed_regions(
            cx,
            TransformedRegions {
                scale: 0.5,
                rotation: 0.,
                clip_right: Some(px(175.)),
            },
        );
        assert_eq!(effect.len(), 1);
        assert_eq!(
            effect[0].bounds,
            scaled(150. * s, 10. * s, 50. * s, 30. * s)
        );
        assert_eq!(
            effect[0].visible_bounds(),
            scaled(150. * s, 10. * s, 25. * s, 30. * s)
        );
    }

    #[crate::test]
    fn turned_native_regions_keep_their_untransformed_frame(cx: &mut TestAppContext) {
        let (s, glass, effect, _) = transformed_regions(
            cx,
            TransformedRegions {
                scale: 0.5,
                rotation: 0.3,
                clip_right: None,
            },
        );
        let (glass, effect) = (glass[0], &effect[0]);
        assert_eq!(glass.bounds, scaled(100. * s, 100. * s, 200. * s, 100. * s));
        assert_eq!(glass.corner_radius, ScaledPixels(20. * s));
        assert_eq!(effect.bounds, scaled(300. * s, 20. * s, 100. * s, 60. * s));
        assert_eq!(effect.corner_radii, Corners::all(ScaledPixels(10. * s)));
    }
}
