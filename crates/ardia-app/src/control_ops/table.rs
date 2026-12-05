use std::time::Duration;

use serde_json::{Value, json};

use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;

pub const A_PERSON_ANSWERS: Duration = Duration::from_secs(110);

pub type Done = Box<dyn FnOnce(Result<Value, ControlError>) + Send + 'static>;

pub type RunNow = fn(&AppCoordinator, u64, &Value) -> Result<Value, ControlError>;

pub type RunLater = fn(&AppCoordinator, u64, Value, Done);

pub enum Run {
    Now(RunNow),
    Later(RunLater),
}

pub struct SocketMethod {
    pub name: &'static str,
    pub mutates: bool,
    pub description: &'static str,
    pub params: fn() -> Value,
    pub result: &'static str,
    pub run: Run,
    pub wait: Option<Duration>,
}

impl SocketMethod {
    pub fn area(&self) -> &'static str {
        self.name.split('.').next().unwrap_or(self.name)
    }

    pub fn catalog_row(&self) -> Value {
        json!({
            "name": self.name,
            "area": self.area(),
            "mutates": self.mutates,
            "description": self.description,
            "params": (self.params)(),
            "result": self.result,
        })
    }

    pub fn checked(&self, params: &Value) -> Result<(), ControlError> {
        let empty = json!({});
        let params = if params.is_null() { &empty } else { params };
        match super::schema::schema_problem(&(self.params)(), params, "params") {
            Some(problem) => Err(ControlError::new(
                "bad_request",
                format!("{}: {problem}", self.name),
            )),
            None => Ok(()),
        }
    }
}

const AREAS: &[&[SocketMethod]] = &[
    super::splits::METHODS,
    super::peek::METHODS,
    super::settings::METHODS,
    super::bookmarks::METHODS,
    super::downloads::METHODS,
    super::history::METHODS,
    super::profiles::METHODS,
    super::pins::METHODS,
    super::sites::METHODS,
    super::extensions::METHODS,
    super::presets::METHODS,
    super::media::METHODS,
    super::secrets::METHODS,
    super::sync::METHODS,
    super::live::METHODS,
    super::menus::METHODS,
    super::windows::METHODS,
    super::tab_engine::METHODS,
    super::devtools::METHODS,
    super::prompts::METHODS,
    super::devtools_inspect::METHODS,
    super::logpoints::METHODS,
    super::perf::METHODS,
    super::offscreen::METHODS,
    super::spaces::METHODS,
    super::shared_folders::METHODS,
    super::favicons::METHODS,
    super::air_traffic::METHODS,
    super::files::METHODS,
    super::page_window_drag::METHODS,
];

pub fn methods() -> impl Iterator<Item = &'static SocketMethod> {
    AREAS.iter().flat_map(|area| area.iter())
}

pub fn connection_closed(connection: u64) {
    super::history::drop_handles(connection);
}

pub fn listed() -> impl Iterator<Item = &'static SocketMethod> {
    methods().filter(|m| !super::menus::UNLISTED.contains(&m.name))
}

pub fn find(name: &str) -> Option<&'static SocketMethod> {
    methods().find(|m| m.name == name)
}

pub fn answer_now(
    coordinator: &AppCoordinator,
    connection: u64,
    method: &SocketMethod,
    params: &Value,
) -> Result<Value, ControlError> {
    method.checked(params)?;
    match method.run {
        Run::Now(run) => run(coordinator, connection, params),
        Run::Later(_) => Err(ControlError::new(
            "failed",
            format!(
                "{} answers later, and this path answers only at once.",
                method.name
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_that_asks_the_user_waits_long_enough_for_a_person_to_answer() {
        let asking: Vec<&SocketMethod> = methods()
            .filter(|m| m.description.contains("Ardia asks"))
            .collect();
        assert!(
            asking.len() >= 4,
            "only {} asking methods found",
            asking.len()
        );
        for method in asking {
            assert!(
                method.wait.is_some_and(|wait| wait >= A_PERSON_ANSWERS),
                "{} asks the user but answers within {:?}",
                method.name,
                method.wait
            );
        }
    }

    #[test]
    fn every_table_method_is_named_once_and_off_the_fixed_catalog() {
        let mut seen = std::collections::HashSet::new();
        for method in methods() {
            assert!(
                seen.insert(method.name),
                "{} is in the table twice",
                method.name
            );
            assert!(
                !crate::control_protocol::CATALOG
                    .iter()
                    .any(|spec| spec.name == method.name),
                "{} is in the table and in CATALOG",
                method.name
            );
            assert!(
                (method.params)().is_object(),
                "{} has no params schema",
                method.name
            );
        }
    }
}
