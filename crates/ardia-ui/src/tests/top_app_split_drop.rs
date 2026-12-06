use ardia_state::model::TabPin;
use ardia_state::{Action, TabId};
use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px};

use super::support::{Browser, release};

fn tile_selector(tab: &TabId) -> &'static str {
    Box::leak(format!("tile:{}", tab.as_str()).into_boxed_str())
}

struct Scene {
    browser: Browser,
    top_app: TabId,
    page: TabId,
}

fn scene(cx: &mut TestAppContext) -> Scene {
    let browser = Browser::open(cx);
    let top_app = browser.new_tab(cx, "https://mail.test/inbox");
    browser.act(
        cx,
        Action::SetPin {
            tab: top_app.clone(),
            pin: Some(TabPin::TILE),
        },
    );
    let page = browser.new_tab(cx, "https://reading.test/");
    browser.act(cx, Action::ActivateTab { tab: page.clone() });
    browser.redraw(cx);
    browser.settle_rows(cx);
    Scene {
        browser,
        top_app,
        page,
    }
}

fn drag_tile_to_page_edge(scene: &Scene, cx: &mut TestAppContext) {
    let tile = scene
        .browser
        .bounds(cx, tile_selector(&scene.top_app))
        .expect("the Top App tile is on screen");
    let page = scene.browser.bounds(cx, "page").expect("the page");
    let edge: Point<Pixels> = point(page.origin.x + page.size.width - px(24.), page.center().y);
    let mut visual = VisualTestContext::from_window(scene.browser.handle.into(), cx);
    visual.simulate_mouse_down(tile.center(), MouseButton::Left, Modifiers::none());
    let steps = 24;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let at = point(
            tile.center().x + (edge.x - tile.center().x) * t,
            tile.center().y + (edge.y - tile.center().y) * t,
        );
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    release(&mut visual, edge);
    scene.browser.redraw(cx);
}

fn assert_copy_split_beside_page(scene: &Scene, url: &str, tabs_before: usize) {
    let state = scene.browser.state();
    let top_app = state
        .tab(scene.top_app.as_str())
        .expect("the Top App is still open");
    assert!(
        top_app.pin.as_ref().is_some_and(TabPin::is_tile),
        "the Top App stays in the Top Apps grid: {:?}",
        top_app.pin
    );
    assert!(
        state.split_of(scene.top_app.as_str()).is_none(),
        "the Top App itself is not pulled into the split"
    );
    let split = state
        .split_of(scene.page.as_str())
        .cloned()
        .expect("the drop makes a split with the page");
    let panes = split.tab_ids();
    assert_eq!(panes.len(), 2, "{panes:?}");
    assert_eq!(panes[0], scene.page, "the copy docks on the right");
    let copy = state.tab(panes[1].as_str()).expect("the copy is listed");
    assert_ne!(copy.id, scene.top_app);
    assert_eq!(copy.url, url);
    assert_eq!(copy.pin, None, "the copy is a normal tab");
    assert_eq!(copy.profile_id, top_app.profile_id);
    assert_eq!(copy.window_id, top_app.window_id);
    assert_eq!(
        scene.browser.tab_count(),
        tabs_before + 1,
        "only the copy is added"
    );
    assert_eq!(scene.browser.active(), copy.id, "the copy takes focus");
}

#[gpui::test]
fn a_loaded_top_app_dragged_into_split_view_splits_a_copy_and_stays_pinned(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx);
    let url = scene
        .browser
        .state()
        .tab(scene.top_app.as_str())
        .map(|t| t.url.clone())
        .expect("the Top App");
    assert!(
        scene
            .browser
            .state()
            .tab(scene.top_app.as_str())
            .is_some_and(|t| t.page.has_page()),
        "the Top App is loaded"
    );
    let before = scene.browser.tab_count();
    drag_tile_to_page_edge(&scene, cx);
    assert_copy_split_beside_page(&scene, &url, before);
}

#[gpui::test]
fn an_unloaded_top_app_dragged_into_split_view_splits_a_copy_at_its_pinned_url(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx);
    scene.browser.act(
        cx,
        Action::UnloadTopApp {
            tab: scene.top_app.clone(),
        },
    );
    scene.browser.redraw(cx);
    let top_app = scene
        .browser
        .state()
        .tab(scene.top_app.as_str())
        .cloned()
        .expect("the Top App");
    assert!(!top_app.page.has_page(), "the Top App is unloaded");
    let url = top_app.pinned_url.clone().unwrap_or(top_app.url.clone());
    let before = scene.browser.tab_count();
    drag_tile_to_page_edge(&scene, cx);
    assert_copy_split_beside_page(&scene, &url, before);
    assert!(
        !scene
            .browser
            .state()
            .tab(scene.top_app.as_str())
            .is_some_and(|t| t.page.has_page()),
        "the unloaded Top App stays unloaded"
    );
}
