use std::path::Path;

use oxc::allocator::Allocator;
use oxc::codegen::Codegen;
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::transformer::{JsxRuntime, TransformOptions, Transformer};

pub const JSX_IMPORT_SOURCE: &str = "ardia/ui";
pub const ES_TARGET: &str = "es2023";
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    JavaScript,
    Jsx,
    TypeScript,
    Tsx,
}

impl SourceKind {
    pub fn from_path(path: &str) -> Option<Self> {
        let extension = Path::new(path).extension()?.to_str()?;
        Some(match extension {
            "js" | "mjs" => SourceKind::JavaScript,
            "jsx" => SourceKind::Jsx,
            "ts" | "mts" => SourceKind::TypeScript,
            "tsx" => SourceKind::Tsx,
            _ => return None,
        })
    }

    pub fn needs_transform(self) -> bool {
        !matches!(self, SourceKind::JavaScript)
    }

    fn source_type(self) -> SourceType {
        match self {
            SourceKind::JavaScript => SourceType::mjs(),
            SourceKind::Jsx => SourceType::jsx(),
            SourceKind::TypeScript => SourceType::ts(),
            SourceKind::Tsx => SourceType::tsx(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {message}")]
pub struct TranspileError {
    pub path: String,
    pub message: String,
}

pub fn transpile(path: &str, source: &str) -> Result<String, TranspileError> {
    let kind = SourceKind::from_path(path).unwrap_or(SourceKind::JavaScript);
    transpile_as(path, source, kind)
}

pub fn transpile_as(path: &str, source: &str, kind: SourceKind) -> Result<String, TranspileError> {
    let fail = |message: String| TranspileError {
        path: path.to_owned(),
        message,
    };
    if source.len() > MAX_SOURCE_BYTES {
        return Err(fail(format!(
            "source is {} bytes, over the {MAX_SOURCE_BYTES} byte limit",
            source.len()
        )));
    }
    if !kind.needs_transform() {
        return Ok(source.to_owned());
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, kind.source_type().with_module(true)).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        let message = parsed
            .diagnostics
            .errors()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(fail(if message.is_empty() {
            "the parser gave up on this source".to_owned()
        } else {
            message
        }));
    }
    let mut program = parsed.program;
    let semantic = SemanticBuilder::new().build(&program);
    let scoping = semantic.semantic.into_scoping();
    let mut options = TransformOptions::from_target(ES_TARGET).map_err(fail)?;
    options.jsx.runtime = JsxRuntime::Automatic;
    options.jsx.development = false;
    options.jsx.import_source = Some(JSX_IMPORT_SOURCE.to_owned());
    let transformed = Transformer::new(&allocator, Path::new(path), &options)
        .build_with_scoping(scoping, &mut program);
    if transformed.diagnostics.has_errors() {
        let message = transformed
            .diagnostics
            .errors()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(fail(message));
    }
    Ok(Codegen::new().build(&program).code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typescript_types_are_stripped() {
        let out = transpile(
            "a.ts",
            "interface P { n: number }\nexport const f = (p: P): number => p.n as number;",
        )
        .unwrap();
        assert!(!out.contains("interface"));
        assert!(out.contains("export const f"));
        assert!(!out.contains(": number"));
    }

    #[test]
    fn tsx_uses_the_automatic_ardia_runtime() {
        let out = transpile(
            "a.tsx",
            "export default function A(p: { n: number }) { return <div class=\"p-2\">{p.n}<>x</></div>; }",
        )
        .unwrap();
        assert!(out.contains("ardia/ui/jsx-runtime"), "{out}");
        assert!(!out.contains("<div"));
        assert!(!out.contains("jsxDEV"));
    }

    #[test]
    fn plain_javascript_passes_through_untouched() {
        let source = "export const a = 1;";
        assert_eq!(transpile("a.js", source).unwrap(), source);
    }

    #[test]
    fn syntax_errors_are_reported_with_the_path() {
        let error = transpile("broken.tsx", "export const = <div>;").unwrap_err();
        assert_eq!(error.path, "broken.tsx");
        assert!(!error.message.is_empty());
    }
}
