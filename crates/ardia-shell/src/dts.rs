use std::fmt::Write as _;

use crate::host_module::{HostExportKind, HostModule, json_string};
use crate::style::{
    COLOR_PREFIXES, KEYWORD_TOKENS, NEGATABLE_PREFIXES, RADIUS_CORNERS, RADIUS_SIZES, SHADOW_SIZES,
    SPACING_PREFIXES, ThemePalette,
};
use crate::ui_runtime::{ELEMENT_METHODS, FLUENT_METHODS, FluentParam};
use crate::widgets::NativeWidgetRegistry;

fn union<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let parts: Vec<String> = items.into_iter().map(json_string).collect();
    if parts.is_empty() {
        "never".to_owned()
    } else {
        parts.join(" | ")
    }
}

fn capitalised(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn doc(out: &mut String, indent: &str, text: Option<&str>) {
    if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
        let _ = writeln!(
            out,
            "{indent}/** {} */",
            text.replace("*/", "* /").replace('\n', " ")
        );
    }
}

const PAYLOADS: &str = r#"  export interface Modifiers { shift: boolean; control: boolean; alt: boolean; platform: boolean }
  export interface ClickPayload { x: number; y: number; clickCount: number; modifiers: Modifiers }
  export interface MousePayload { x: number; y: number; clickCount: number; modifiers: Modifiers }
  export interface HoverPayload { hovered: boolean }
  export interface ScrollPayload { dx: number; dy: number; unit: "pixels" | "lines" }
  export interface KeyPayload { key: string; keyChar: string | null; held: boolean; modifiers: Modifiers }
  export type Child = Element | string | number | boolean | null | undefined | Child[];
  export type Handler<P> = (payload: P, cx: ViewContext<any>) => void | Promise<void>;
  export interface ViewContext<P = Record<string, unknown>> {
    readonly viewId: number;
    readonly props: P;
    notify(): void;
    useState<T>(initial: T | (() => T)): [T, (next: T | ((previous: T) => T)) => void];
    useRef<T>(initial: T): { current: T };
  }
  export interface EventProps {
    class?: StyleClasses;
    className?: StyleClasses;
    key?: string | number;
    children?: Child;
    onClick?: Handler<ClickPayload>;
    onMouseDown?: Handler<MousePayload>;
    onMouseUp?: Handler<MousePayload>;
    onMouseMove?: Handler<MousePayload>;
    onHover?: Handler<HoverPayload>;
    onScroll?: Handler<ScrollPayload>;
    onKeyDown?: Handler<KeyPayload>;
  }
  export class View<P = Record<string, unknown>> {
    constructor(props: P, cx: ViewContext<P>);
    readonly props: P;
    render(cx: ViewContext<P>): Child;
  }
  export function div(): Element;
  export function v_flex(): Element;
  export function h_flex(): Element;
  export function text(content: string | number | null | undefined): Element;
  export function svg(path: string): Element;
  export function img(src: string): Element;
  export function widget(name: string, props?: Record<string, unknown>): Element;
  export function slot(name: string): Element;
  export function Fragment(props: { children?: Child }): Child[];
  export function jsx(type: unknown, props: Record<string, unknown> | null, key?: string | number): Child;
  export function jsxs(type: unknown, props: Record<string, unknown> | null, key?: string | number): Child;
  export function isElement(value: unknown): value is Element;
  export namespace JSX {
    type Element = Child;
    interface ElementChildrenAttribute { children: {} }
    interface IntrinsicElements {
      div: EventProps;
      text: EventProps;
      svg: EventProps & { path: string };
      img: EventProps & { src: string };
      slot: { name: string; key?: string | number };
      widget: EventProps & { name: string; [prop: string]: unknown };
    }
  }
"#;

pub fn generate_dts(
    modules: &[HostModule],
    widgets: &NativeWidgetRegistry,
    palette: &ThemePalette,
) -> String {
    let mut out = String::new();
    let mut tokens: Vec<&str> = palette.names().collect();
    for token in ThemePalette::TOKENS {
        if !tokens.contains(token) {
            tokens.push(token);
        }
    }
    tokens.sort_unstable();
    out.push_str("declare module \"ardia/ui\" {\n");
    let _ = writeln!(
        out,
        "  export type ThemeToken = {};",
        union(tokens.iter().copied())
    );
    out.push_str("  export type Length = number | `${number}px` | `${number}rem` | `${number}%` | \"auto\" | \"full\";\n");
    out.push_str("  export type Color = ThemeToken | `${ThemeToken}/${number}` | \"white\" | \"black\" | \"transparent\" | `#${string}` | `rgb(${string})` | `rgba(${string})` | `hsl(${string})` | `hsla(${string})`;\n");
    let _ = writeln!(
        out,
        "  export type StyleKeyword = {};",
        union(KEYWORD_TOKENS.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type SpacingPrefix = {};",
        union(SPACING_PREFIXES.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type NegatablePrefix = {};",
        union(NEGATABLE_PREFIXES.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type ColorPrefix = {};",
        union(COLOR_PREFIXES.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type RadiusSize = {};",
        union(RADIUS_SIZES.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type RadiusCorner = {};",
        union(RADIUS_CORNERS.iter().copied())
    );
    let _ = writeln!(
        out,
        "  export type ShadowSize = {};",
        union(SHADOW_SIZES.iter().copied())
    );
    out.push_str("  export type BaseStyleToken =\n");
    out.push_str("    | StyleKeyword\n");
    out.push_str("    | `${SpacingPrefix}-${number}` | `${SpacingPrefix}-${number}/${number}` | `${SpacingPrefix}-[${string}]` | `${SpacingPrefix}-full` | `${SpacingPrefix}-auto` | `${SpacingPrefix}-px`\n");
    out.push_str("    | `-${NegatablePrefix}-${number}` | `-${NegatablePrefix}-[${string}]`\n");
    out.push_str("    | `rounded-${RadiusSize}` | `rounded-${RadiusCorner}` | `rounded-${RadiusCorner}-${RadiusSize}` | `rounded-[${string}]`\n");
    out.push_str("    | `border-${number}` | `border-${\"x\" | \"y\" | \"t\" | \"r\" | \"b\" | \"l\"}` | `border-${\"x\" | \"y\" | \"t\" | \"r\" | \"b\" | \"l\"}-${number}` | `border-[${string}]`\n");
    out.push_str("    | `${ColorPrefix}-${ThemeToken}` | `${ColorPrefix}-${ThemeToken}/${number}` | `${ColorPrefix}-white` | `${ColorPrefix}-black` | `${ColorPrefix}-transparent` | `${ColorPrefix}-[${string}]`\n");
    out.push_str("    | `text-[${string}]` | `font-[${number}]` | `leading-[${string}]` | `line-clamp-${number}`\n");
    out.push_str("    | `opacity-${number}` | `opacity-[${number}]` | `shadow-${ShadowSize}` | `aspect-[${string}]`;\n");
    out.push_str("  export type StyleToken = BaseStyleToken | `hover:${BaseStyleToken}` | `active:${BaseStyleToken}`;\n");
    out.push_str("  export type StyleClasses = string;\n");
    out.push_str("  export interface Element {\n");
    for (name, signature) in ELEMENT_METHODS {
        let _ = writeln!(out, "    {name}{signature};");
    }
    for method in FLUENT_METHODS {
        let parameter = match method.param {
            FluentParam::None => String::new(),
            FluentParam::Length => "value: Length".to_owned(),
            FluentParam::Color => "value: Color".to_owned(),
            FluentParam::Number => "value: number".to_owned(),
            FluentParam::Raw(ts) => format!("value: {ts}"),
        };
        let _ = writeln!(
            out,
            "    /** class `{}` */",
            method.template.replace('$', "…")
        );
        let _ = writeln!(out, "    {}({parameter}): this;", method.name);
    }
    out.push_str("  }\n");
    out.push_str(PAYLOADS);
    out.push_str("}\n\n");
    out.push_str("declare module \"ardia/ui/jsx-runtime\" {\n");
    out.push_str("  export { jsx, jsxs, Fragment, JSX } from \"ardia/ui\";\n");
    out.push_str("}\n\n");
    out.push_str("declare module \"ardia/widgets\" {\n");
    out.push_str("  import type { Element, EventProps, Handler } from \"ardia/ui\";\n");
    for (name, widget) in widgets.iter() {
        doc(&mut out, "  ", widget.doc());
        let mut events = String::new();
        for (event, payload) in widget.events() {
            let _ = write!(events, " on{}?: Handler<{payload}>;", capitalised(event));
        }
        let _ = writeln!(
            out,
            "  export function {name}(props: Omit<EventProps, \"children\"> & ({}) & {{{events} }}): Element;",
            widget.props_type()
        );
    }
    out.push_str("}\n");
    for module in modules {
        out.push('\n');
        doc(&mut out, "", module.doc.as_deref());
        let _ = writeln!(out, "declare module {} {{", json_string(&module.name));
        for export in &module.exports {
            doc(&mut out, "  ", export.doc.as_deref());
            let params = export
                .signature
                .params
                .iter()
                .map(|(name, ts)| format!("{name}: {ts}"))
                .collect::<Vec<_>>()
                .join(", ");
            let returns = &export.signature.returns;
            let _ = match export.kind {
                HostExportKind::Sync(_) => writeln!(
                    out,
                    "  export function {}({params}): {returns};",
                    export.name
                ),
                HostExportKind::Async(_) => {
                    writeln!(
                        out,
                        "  export function {}({params}): Promise<{returns}>;",
                        export.name
                    )
                }
                HostExportKind::Event => {
                    let payload = export
                        .signature
                        .params
                        .first()
                        .map(|(_, ts)| ts.as_str())
                        .unwrap_or("unknown");
                    writeln!(
                        out,
                        "  export const {}: {{ on(callback: (payload: {payload}) => void): () => void }};",
                        export.name
                    )
                }
            };
        }
        out.push_str("}\n");
    }
    out
}
