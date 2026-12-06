use ardia_state::actions::{Action, NewTab};
use ardia_state::windows::WindowKind;
use serde_json::{Value, json};

use crate::control_protocol::{OPEN_URLS, OPEN_WINDOW, QUITTING};
use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;
use crate::links::Batch;

pub const LAUNCH_URLS: usize = 64;
pub const LINK_BATCHES: &str = "launch_link_batches";
pub const WINDOWS_OPENED: &str = "launch_windows_opened";
pub const LAUNCH_ONLY_REFUSAL: &str = "This connection can only open links.";

pub fn opens_launch_links(method: &str) -> bool {
    matches!(
        method,
        "open_url" | crate::control_protocol::OPEN_QUEUED | OPEN_URLS | OPEN_WINDOW
    )
}

fn launch_urls(method: &str, params: &Value, required: bool) -> Result<Vec<String>, ControlError> {
    let malformed = || {
        ControlError::new(
            "bad_request",
            format!("{method}: urls must be a list of up to {LAUNCH_URLS} links."),
        )
    };
    let items = match params.get("urls") {
        None if !required => return Ok(Vec::new()),
        Some(Value::Array(items)) if items.len() <= LAUNCH_URLS => items,
        _ => return Err(malformed()),
    };
    if required && items.is_empty() {
        return Err(malformed());
    }
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned).ok_or_else(malformed))
        .collect()
}

fn launch_window_target(input: &str, search: &str) -> Option<String> {
    if !crate::links::is_openable(input)
        || crate::links::runs_javascript(input)
        || crate::links::has_unsafe_character(&input.replace(' ', ""))
    {
        return None;
    }
    crate::links::admit_incoming_url(&ardia_state::omnibox::url::resolve_input(input, search))
}

impl AppCoordinator {
    pub(crate) fn open_launch_urls(&self, params: &Value) -> Result<Value, ControlError> {
        if let Some(problem) = crate::control_methods::params_problem(OPEN_URLS, params, &["urls"])
        {
            return Err(problem);
        }
        let urls = launch_urls(OPEN_URLS, params, true)?;
        let openable: Vec<&String> = urls
            .iter()
            .filter(|url| crate::links::is_openable(url))
            .collect();
        let len = openable.len();
        let id = self.new_link_batch();
        let mut opened = 0;
        for (index, url) in openable.into_iter().enumerate() {
            if self.open_url_at(url, Batch { index, len, id }) {
                opened += 1;
            }
        }
        if len > 1 {
            ardia_telemetry::counts::count(LINK_BATCHES);
        }
        Ok(json!({ "opened": opened }))
    }

    pub(crate) fn open_launch_window(&self, params: &Value) -> Result<Value, ControlError> {
        if let Some(problem) =
            crate::control_methods::params_problem(OPEN_WINDOW, params, &["private", "urls"])
        {
            return Err(problem);
        }
        let private = match params.get("private") {
            None => false,
            Some(Value::Bool(private)) => *private,
            Some(_) => {
                return Err(ControlError::new(
                    "bad_request",
                    format!("{OPEN_WINDOW}: private must be true or false."),
                ));
            }
        };
        let urls = launch_urls(OPEN_WINDOW, params, false)?;
        let search = self.store().snapshot().default_search_engine().url;
        let Some(targets) = urls
            .iter()
            .map(|input| launch_window_target(input, &search))
            .collect::<Option<Vec<String>>>()
        else {
            return Err(ControlError::new("bad_request", "that url can't be opened"));
        };
        if self.is_shutting_down() {
            return Err(ControlError::new("failed", QUITTING));
        }
        ardia_telemetry::counts::count(WINDOWS_OPENED);
        if !private && urls.is_empty() {
            self.open_home_window_now(None);
            return Ok(json!({ "opened": true }));
        }
        let mut targets = targets.into_iter();
        let failed = |problem: ardia_state::actions::ActionError| {
            ControlError::new("failed", problem.to_string())
        };
        let opened = self
            .dispatch_action(Action::OpenWindow {
                kind: if private {
                    WindowKind::Incognito
                } else {
                    WindowKind::Main
                },
                profile: None,
                url: targets.next(),
                frame: None,
            })
            .map_err(failed)?;
        let window = opened
            .window
            .ok_or_else(|| ControlError::new("failed", "no window opened"))?;
        let mut last = opened.tab;
        for url in targets {
            let added = self
                .dispatch_action(Action::NewTab {
                    window: window.clone(),
                    tab: NewTab {
                        url: Some(url),
                        background: true,
                        after: last.clone(),
                        ..NewTab::default()
                    },
                })
                .map_err(failed)?;
            last = added.tab.or(last);
        }
        Ok(json!({ "opened": true }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ardia_engine::{BrowserEngine, MockBrowserEngine};
    use ardia_state::BrowserStore;
    use ardia_state::settings::SettingsPatch;
    use ardia_state::windows::WindowKind;
    use serde_json::json;

    use crate::coordinator::{AppCoordinator, CoordinatorConfig};

    fn app(patch: SettingsPatch) -> Arc<AppCoordinator> {
        let store = Arc::new(BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("launch-open"),
        ));
        let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, CoordinatorConfig::default());
        app.start();
        settle(&app);
        app.dispatch_action(ardia_state::actions::Action::UpdateSettings {
            patch,
            from_sync: false,
        })
        .unwrap();
        settle(&app);
        app.take_effects();
        app
    }

    fn settle(app: &AppCoordinator) {
        for _ in 0..12 {
            app.poll_parked();
            if app.pump().rounds == 0 && app.poll_parked() == 0 {
                break;
            }
        }
    }

    fn main_urls(app: &AppCoordinator) -> Vec<String> {
        let state = app.store().snapshot();
        state
            .window_order
            .iter()
            .filter(|w| state.windows[*w].kind == WindowKind::Main)
            .flat_map(|w| state.windows[w].tab_ids.clone())
            .map(|t| state.tabs[&t].url.clone())
            .collect()
    }

    fn windows(app: &AppCoordinator, kind: WindowKind) -> Vec<(usize, Vec<String>)> {
        let state = app.store().snapshot();
        state
            .window_order
            .iter()
            .filter(|w| state.windows[*w].kind == kind)
            .map(|w| {
                let tabs = &state.windows[w].tab_ids;
                (
                    tabs.len(),
                    tabs.iter().map(|t| state.tabs[t].url.clone()).collect(),
                )
            })
            .collect()
    }

    fn links_first() -> SettingsPatch {
        SettingsPatch::new()
            .set("openLinksInLittleArdia", false)
            .set("appLinksFirst", true)
    }

    #[test]
    fn a_launch_batch_keeps_its_order_when_links_from_other_apps_go_first() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let app = app(links_first());
        assert_eq!(
            app.answer_control("open_url", &json!({ "url": "https://first.test/" }))
                .unwrap(),
            json!({ "opened": true })
        );
        settle(&app);
        let links = ["https://a.test/", "https://b.test/", "https://c.test/"];
        assert_eq!(
            app.answer_control("open_urls", &json!({ "urls": links }))
                .unwrap(),
            json!({ "opened": 3 })
        );
        settle(&app);
        let all = main_urls(&app);
        let at = all.iter().position(|u| u == "https://a.test/").unwrap();
        assert_eq!(all[at..at + 3], links, "{all:?}");
    }

    #[test]
    fn a_launch_batch_counts_only_the_links_it_opens_and_rejects_bad_lists() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let app = app(links_first());
        assert_eq!(
            app.answer_control(
                "open_urls",
                &json!({ "urls": ["https://ok.test/", "javascript:alert(1)", "", "https://two.test/"] })
            )
            .unwrap(),
            json!({ "opened": 2 })
        );
        for bad in [
            json!({}),
            json!({ "urls": [] }),
            json!({ "urls": "https://a.test/" }),
            json!({ "urls": [1] }),
            json!({ "urls": vec!["https://a.test/"; 65] }),
            json!({ "urls": ["https://a.test/"], "window": "w1" }),
        ] {
            let error = app.answer_control("open_urls", &bad).unwrap_err();
            assert_eq!(error.code, "bad_request", "{bad}");
        }
    }

    #[test]
    fn a_launch_window_opens_its_links_in_order_in_a_window_of_its_own() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let app = app(links_first());
        let before = windows(&app, WindowKind::Main).len();
        assert_eq!(
            app.answer_control(
                "open_window",
                &json!({ "urls": ["https://b.test/", "https://a.test/"] })
            )
            .unwrap(),
            json!({ "opened": true })
        );
        settle(&app);
        let main = windows(&app, WindowKind::Main);
        assert_eq!(main.len(), before + 1);
        let (_, urls) = main.last().unwrap();
        assert_eq!(urls, &["https://b.test/", "https://a.test/"]);
        app.answer_control("open_window", &json!({ "private": false }))
            .unwrap();
        settle(&app);
        assert_eq!(windows(&app, WindowKind::Main).len(), before + 2);
    }

    #[test]
    fn a_launch_window_keeps_its_order_wherever_new_tabs_go() {
        for position in ["top", "nextToCurrent", "bottom"] {
            let _scope = crate::control_scope::ControlScope::isolated();
            let app = app(links_first().set("newTabPosition", position));
            let links = ["https://a.test/", "https://b.test/", "https://c.test/"];
            for private in [false, true] {
                app.answer_control("open_window", &json!({ "private": private, "urls": links }))
                    .unwrap();
                settle(&app);
                let kind = if private {
                    WindowKind::Incognito
                } else {
                    WindowKind::Main
                };
                let (_, urls) = windows(&app, kind).last().cloned().unwrap();
                assert_eq!(urls, links, "{position} private={private}");
            }
        }
    }

    #[test]
    fn a_private_launch_window_opens_a_private_window_and_searches_text() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let app = app(links_first());
        assert!(windows(&app, WindowKind::Incognito).is_empty());
        app.answer_control("open_window", &json!({ "private": true }))
            .unwrap();
        settle(&app);
        assert_eq!(windows(&app, WindowKind::Incognito).len(), 1);
        app.answer_control(
            "open_window",
            &json!({ "private": true, "urls": ["https://a.test/", "? launch words"] }),
        )
        .unwrap();
        settle(&app);
        let private = windows(&app, WindowKind::Incognito);
        assert_eq!(private.len(), 2);
        let (count, urls) = private.last().unwrap();
        assert_eq!(*count, 2);
        assert_eq!(urls[0], "https://a.test/");
        assert!(urls[1].contains("launch%20words"), "{urls:?}");
    }

    #[test]
    fn a_launch_window_refuses_scripts_and_bad_params_without_opening_anything() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let app = app(links_first());
        let before = app.store().snapshot().window_order.len();
        for bad in [
            json!({ "urls": ["javascript:alert(1)"] }),
            json!({ "urls": ["data:text/html,<script>alert(1)</script>"] }),
            json!({ "urls": ["view-source:https://a.test/"] }),
            json!({ "urls": ["https://a.test/", "chrome://net-internals"] }),
            json!({ "urls": ["https://a.test/\u{200b}"] }),
            json!({ "urls": [""] }),
            json!({ "urls": "https://a.test/" }),
            json!({ "urls": vec!["https://a.test/"; 65] }),
            json!({ "private": "yes" }),
            json!({ "window": "w1" }),
        ] {
            let error = app.answer_control("open_window", &bad).unwrap_err();
            assert_eq!(error.code, "bad_request", "{bad}");
        }
        settle(&app);
        assert_eq!(app.store().snapshot().window_order.len(), before);
    }
}
