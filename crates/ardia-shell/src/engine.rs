use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::host_module::HostRegistry;
use crate::loader::ModuleSource;
use crate::runtime::HostLink;

pub type ViewId = u64;
pub type HandlerId = u32;
pub type CallId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Syntax,
    Link,
    Exception,
    Timeout,
    OutOfMemory,
    Internal,
}

impl ErrorKind {
    pub fn title(self) -> &'static str {
        match self {
            ErrorKind::Syntax => "Syntax error",
            ErrorKind::Link => "Module link error",
            ErrorKind::Exception => "Script exception",
            ErrorKind::Timeout => "Script timed out",
            ErrorKind::OutOfMemory => "Script ran out of memory",
            ErrorKind::Internal => "Shell runtime error",
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.title())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind}: {message}")]
pub struct ScriptError {
    pub kind: ErrorKind,
    pub message: String,
    pub stack: Option<String>,
}

impl ScriptError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            stack: None,
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineLimits {
    pub memory_bytes: usize,
    pub turn_budget: Duration,
    pub max_stack_bytes: usize,
    pub max_nodes: usize,
}

impl Default for EngineLimits {
    fn default() -> Self {
        Self {
            memory_bytes: 64 * 1024 * 1024,
            turn_budget: Duration::from_millis(100),
            max_stack_bytes: 1024 * 1024,
            max_nodes: crate::snapshot::MAX_NODES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderOutput {
    pub wire: String,
}

#[derive(Clone)]
pub struct EngineEnv {
    pub limits: EngineLimits,
    pub host: Arc<HostRegistry>,
    pub sources: Arc<dyn ModuleSource>,
    pub widget_names: Arc<[String]>,
    pub link: HostLink,
}

pub trait ScriptEngine {
    fn load(&mut self, specifier: &str) -> Result<(), ScriptError>;
    fn mount(
        &mut self,
        view: ViewId,
        specifier: &str,
        export: &str,
        props_json: &str,
    ) -> Result<(), ScriptError>;
    fn unmount(&mut self, view: ViewId);
    fn render(&mut self, view: ViewId) -> Result<RenderOutput, ScriptError>;
    fn dispatch(
        &mut self,
        view: ViewId,
        generation: u64,
        handler: HandlerId,
        payload_json: &str,
    ) -> Result<bool, ScriptError>;
    fn settle(&mut self, call: CallId, outcome: Result<String, String>) -> Result<(), ScriptError>;
    fn emit(&mut self, module: &str, event: &str, payload_json: &str) -> Result<(), ScriptError>;
    fn take_dirty(&mut self) -> Result<Vec<ViewId>, ScriptError>;
    fn render_calls(&self) -> u64;
    fn is_poisoned(&self) -> bool;
}

pub trait EngineFactory: Send + Sync + 'static {
    fn create(&self, env: EngineEnv) -> Result<Box<dyn ScriptEngine>, ScriptError>;
}
