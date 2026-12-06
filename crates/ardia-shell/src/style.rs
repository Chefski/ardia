use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AbsoluteLength, AlignContent, AlignItems, BorderStyle, BoxShadow, CursorStyle, DefiniteLength,
    Display, FlexDirection, FlexWrap, FontStyle, FontWeight, Hsla, Length, Overflow, Position,
    Rgba, SharedString, StrikethroughStyle, StyleRefinement, TextAlign, TextOverflow,
    UnderlineStyle, Visibility, WhiteSpace, hsla, point, px, relative, rems,
};

pub const MAX_LENGTH_PX: f32 = 100_000.0;
pub const MAX_STYLE_CACHE_ENTRIES: usize = 8192;
pub const MAX_LINE_CLAMP: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct ThemePalette {
    tokens: HashMap<SharedString, Hsla>,
}

impl ThemePalette {
    pub const TOKENS: &'static [&'static str] = &[
        "background",
        "surface",
        "surface-hover",
        "elevated",
        "foreground",
        "muted",
        "accent",
        "accent-foreground",
        "border",
        "subtle",
        "danger",
        "warning",
        "success",
    ];

    pub fn empty() -> Self {
        Self {
            tokens: HashMap::new(),
        }
    }

    pub fn dark() -> Self {
        Self::from_hex(&[
            ("background", 0x1e1e2eff),
            ("surface", 0x262637ff),
            ("surface-hover", 0x30304aff),
            ("elevated", 0x2d2d42ff),
            ("foreground", 0xe6e6f0ff),
            ("muted", 0x9a9ab0ff),
            ("accent", 0x7aa2f7ff),
            ("accent-foreground", 0x10101aff),
            ("border", 0x3a3a52ff),
            ("subtle", 0x2e2e44ff),
            ("danger", 0xf7768eff),
            ("warning", 0xe0af68ff),
            ("success", 0x9ece6aff),
        ])
    }

    pub fn light() -> Self {
        Self::from_hex(&[
            ("background", 0xffffffff),
            ("surface", 0xf4f4f7ff),
            ("surface-hover", 0xe9e9eeff),
            ("elevated", 0xffffffff),
            ("foreground", 0x1c1c24ff),
            ("muted", 0x6b6b7bff),
            ("accent", 0x2f6fedff),
            ("accent-foreground", 0xffffffff),
            ("border", 0xd9d9e0ff),
            ("subtle", 0xececf1ff),
            ("danger", 0xd23c55ff),
            ("warning", 0xb7791fff),
            ("success", 0x2f855aff),
        ])
    }

    fn from_hex(entries: &[(&'static str, u32)]) -> Self {
        let tokens = entries
            .iter()
            .map(|(name, hex)| (SharedString::new_static(name), Hsla::from(gpui::rgba(*hex))))
            .collect();
        Self { tokens }
    }

    pub fn with(mut self, name: impl Into<SharedString>, color: impl Into<Hsla>) -> Self {
        self.set(name, color);
        self
    }

    pub fn set(&mut self, name: impl Into<SharedString>, color: impl Into<Hsla>) {
        self.tokens
            .insert(name.into(), sanitize_color(color.into()));
    }

    pub fn get(&self, name: &str) -> Option<Hsla> {
        self.tokens.get(name).copied()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.tokens.keys().map(|name| name.as_ref())
    }
}

impl Default for ThemePalette {
    fn default() -> Self {
        Self::dark()
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompiledStyle {
    pub base: StyleRefinement,
    pub hover: Option<StyleRefinement>,
    pub active: Option<StyleRefinement>,
    pub needs_id: bool,
    pub applied: u32,
    pub unknown: Vec<SharedString>,
}

impl CompiledStyle {
    pub fn is_empty(&self) -> bool {
        self.base == StyleRefinement::default() && self.hover.is_none() && self.active.is_none()
    }
}

pub struct StyleCache {
    palette: Arc<ThemePalette>,
    entries: HashMap<Arc<str>, Arc<CompiledStyle>>,
    hits: u64,
    misses: u64,
}

impl StyleCache {
    pub fn new(palette: Arc<ThemePalette>) -> Self {
        Self {
            palette,
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn palette(&self) -> &Arc<ThemePalette> {
        &self.palette
    }

    pub fn set_palette(&mut self, palette: Arc<ThemePalette>) {
        if *palette != *self.palette {
            self.entries.clear();
        }
        self.palette = palette;
    }

    pub fn get(&mut self, classes: &str) -> Arc<CompiledStyle> {
        if let Some(found) = self.entries.get(classes) {
            self.hits += 1;
            return found.clone();
        }
        self.misses += 1;
        if self.entries.len() >= MAX_STYLE_CACHE_ENTRIES {
            self.entries.clear();
        }
        let compiled = Arc::new(compile(classes, &self.palette));
        self.entries.insert(Arc::from(classes), compiled.clone());
        compiled
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn misses(&self) -> u64 {
        self.misses
    }
}

pub fn compile(classes: &str, palette: &ThemePalette) -> CompiledStyle {
    let mut compiled = CompiledStyle::default();
    for token in classes.split_whitespace() {
        let (variant, body) = split_variant(token);
        let target = match variant {
            Variant::Base => &mut compiled.base,
            Variant::Hover => compiled.hover.get_or_insert_with(StyleRefinement::default),
            Variant::Active => compiled.active.get_or_insert_with(StyleRefinement::default),
            Variant::Unknown => {
                compiled.unknown.push(SharedString::from(token.to_owned()));
                continue;
            }
        };
        if apply_token(body, palette, target) {
            compiled.applied += 1;
        } else {
            compiled.unknown.push(SharedString::from(token.to_owned()));
        }
    }
    let scrolls = matches!(compiled.base.overflow.x, Some(Overflow::Scroll))
        || matches!(compiled.base.overflow.y, Some(Overflow::Scroll));
    compiled.needs_id = scrolls || compiled.hover.is_some() || compiled.active.is_some();
    compiled
}

enum Variant {
    Base,
    Hover,
    Active,
    Unknown,
}

fn split_variant(token: &str) -> (Variant, &str) {
    if token.starts_with('[') {
        return (Variant::Base, token);
    }
    match token.split_once(':') {
        Some(("hover", body)) => (Variant::Hover, body),
        Some(("active", body)) => (Variant::Active, body),
        Some((prefix, _)) if !prefix.contains('[') => (Variant::Unknown, token),
        _ => (Variant::Base, token),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Len {
    Px(f32),
    Rems(f32),
    Fraction(f32),
    Auto,
}

impl Len {
    fn negate(self) -> Self {
        match self {
            Len::Px(value) => Len::Px(-value),
            Len::Rems(value) => Len::Rems(-value),
            Len::Fraction(value) => Len::Fraction(-value),
            Len::Auto => Len::Auto,
        }
    }

    fn non_negative(self) -> Self {
        match self {
            Len::Px(value) => Len::Px(value.max(0.0)),
            Len::Rems(value) => Len::Rems(value.max(0.0)),
            Len::Fraction(value) => Len::Fraction(value.max(0.0)),
            Len::Auto => Len::Auto,
        }
    }

    fn length(self) -> Length {
        match self {
            Len::Px(value) => Length::Definite(px(value).into()),
            Len::Rems(value) => Length::Definite(rems(value).into()),
            Len::Fraction(value) => Length::Definite(relative(value)),
            Len::Auto => Length::Auto,
        }
    }

    fn definite(self) -> Option<DefiniteLength> {
        match self {
            Len::Px(value) => Some(px(value).into()),
            Len::Rems(value) => Some(rems(value).into()),
            Len::Fraction(value) => Some(relative(value)),
            Len::Auto => None,
        }
    }

    fn absolute(self) -> Option<AbsoluteLength> {
        match self {
            Len::Px(value) => Some(AbsoluteLength::Pixels(px(value))),
            Len::Rems(value) => Some(AbsoluteLength::Rems(rems(value))),
            Len::Fraction(_) | Len::Auto => None,
        }
    }
}

pub fn sanitize_px(value: f32) -> Option<f32> {
    value
        .is_finite()
        .then(|| value.clamp(-MAX_LENGTH_PX, MAX_LENGTH_PX))
}

fn sanitize_rems(value: f32) -> Option<f32> {
    let limit = MAX_LENGTH_PX / 16.0;
    value.is_finite().then(|| value.clamp(-limit, limit))
}

fn sanitize_fraction(value: f32) -> Option<f32> {
    value.is_finite().then(|| value.clamp(-10.0, 10.0))
}

fn sanitize_color(color: Hsla) -> Hsla {
    let unit = |value: f32| {
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    hsla(unit(color.h), unit(color.s), unit(color.l), unit(color.a))
}

fn parse_number(text: &str) -> Option<f32> {
    if text.is_empty() || text.len() > 32 {
        return None;
    }
    text.parse::<f32>().ok().filter(|value| value.is_finite())
}

fn scale_len(value: &str) -> Option<Len> {
    match value {
        "auto" => return Some(Len::Auto),
        "full" => return Some(Len::Fraction(1.0)),
        "px" => return Some(Len::Px(1.0)),
        _ => {}
    }
    if let Some(inner) = bracketed(value) {
        return arbitrary_len(inner);
    }
    if let Some((numerator, denominator)) = value.split_once('/') {
        let numerator = parse_number(numerator)?;
        let denominator = parse_number(denominator)?;
        if denominator == 0.0 {
            return None;
        }
        return sanitize_fraction(numerator / denominator).map(Len::Fraction);
    }
    let steps = parse_number(value)?;
    sanitize_px(steps * 4.0).map(Len::Px)
}

fn bracketed(value: &str) -> Option<&str> {
    value.strip_prefix('[')?.strip_suffix(']')
}

fn arbitrary_len(inner: &str) -> Option<Len> {
    let inner = inner.trim();
    match inner {
        "auto" => return Some(Len::Auto),
        "full" => return Some(Len::Fraction(1.0)),
        _ => {}
    }
    if let Some(number) = inner.strip_suffix("px") {
        return sanitize_px(parse_number(number)?).map(Len::Px);
    }
    if let Some(number) = inner.strip_suffix("rem") {
        return sanitize_rems(parse_number(number)?).map(Len::Rems);
    }
    if let Some(number) = inner.strip_suffix('%') {
        return sanitize_fraction(parse_number(number)? / 100.0).map(Len::Fraction);
    }
    sanitize_px(parse_number(inner)?).map(Len::Px)
}

pub fn parse_color(value: &str, palette: &ThemePalette) -> Option<Hsla> {
    if let Some(inner) = bracketed(value) {
        return parse_css_color(&inner.replace('_', " "));
    }
    let (name, alpha) = match value.split_once('/') {
        Some((name, alpha)) => (name, Some(parse_number(alpha)?.clamp(0.0, 100.0) / 100.0)),
        None => (value, None),
    };
    let color = match name {
        "white" => gpui::white(),
        "black" => gpui::black(),
        "transparent" => gpui::transparent_black(),
        _ => palette.get(name)?,
    };
    Some(match alpha {
        Some(alpha) => color.opacity(alpha),
        None => color,
    })
}

pub fn parse_css_color(text: &str) -> Option<Hsla> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        return parse_hex(hex);
    }
    let (name, args) = text.split_once('(')?;
    let args = args.strip_suffix(')')?;
    let parts: Vec<f32> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(|part| match part.strip_suffix('%') {
            Some(number) => parse_number(number).map(|value| value / 100.0),
            None => parse_number(part),
        })
        .collect::<Option<Vec<f32>>>()?;
    let alpha = |index: usize| parts.get(index).copied().unwrap_or(1.0).clamp(0.0, 1.0);
    match name.trim() {
        "rgb" | "rgba" if parts.len() >= 3 => {
            let channel = |value: f32| (value / 255.0).clamp(0.0, 1.0);
            Some(sanitize_color(Hsla::from(Rgba {
                r: channel(parts[0]),
                g: channel(parts[1]),
                b: channel(parts[2]),
                a: alpha(3),
            })))
        }
        "hsl" | "hsla" if parts.len() >= 3 => {
            let hue = (parts[0].rem_euclid(360.0)) / 360.0;
            let unit = |value: f32| if value > 1.0 { value / 100.0 } else { value };
            Some(sanitize_color(hsla(
                hue,
                unit(parts[1]).clamp(0.0, 1.0),
                unit(parts[2]).clamp(0.0, 1.0),
                alpha(3),
            )))
        }
        _ => None,
    }
}

fn parse_hex(hex: &str) -> Option<Hsla> {
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let expand = |text: &str| -> String { text.chars().flat_map(|c| [c, c]).collect() };
    let full = match hex.len() {
        3 => format!("{}ff", expand(hex)),
        4 => expand(hex),
        6 => format!("{hex}ff"),
        8 => hex.to_owned(),
        _ => return None,
    };
    let value = u32::from_str_radix(&full, 16).ok()?;
    Some(Hsla::from(gpui::rgba(value)))
}

fn apply_token(token: &str, palette: &ThemePalette, style: &mut StyleRefinement) -> bool {
    if token.is_empty() || token.len() > 256 {
        return false;
    }
    if apply_keyword(token, style) {
        return true;
    }
    let (negative, body) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    if negative {
        return apply_signed(body, true, style);
    }
    apply_signed(body, false, style)
        || apply_rounded(body, style)
        || apply_border(body, palette, style)
        || apply_text(body, palette, style)
        || apply_misc(body, palette, style)
}

fn apply_keyword(token: &str, style: &mut StyleRefinement) -> bool {
    match token {
        "flex" => style.display = Some(Display::Flex),
        "block" => style.display = Some(Display::Block),
        "grid" => style.display = Some(Display::Grid),
        "hidden" => style.display = Some(Display::None),
        "visible" => style.visibility = Some(Visibility::Visible),
        "invisible" => style.visibility = Some(Visibility::Hidden),
        "flex-row" => style.flex_direction = Some(FlexDirection::Row),
        "flex-col" => style.flex_direction = Some(FlexDirection::Column),
        "flex-row-reverse" => style.flex_direction = Some(FlexDirection::RowReverse),
        "flex-col-reverse" => style.flex_direction = Some(FlexDirection::ColumnReverse),
        "flex-wrap" => style.flex_wrap = Some(FlexWrap::Wrap),
        "flex-nowrap" => style.flex_wrap = Some(FlexWrap::NoWrap),
        "flex-wrap-reverse" => style.flex_wrap = Some(FlexWrap::WrapReverse),
        "flex-1" => {
            style.flex_grow = Some(1.0);
            style.flex_shrink = Some(1.0);
            style.flex_basis = Some(relative(0.0).into());
        }
        "flex-auto" => {
            style.flex_grow = Some(1.0);
            style.flex_shrink = Some(1.0);
            style.flex_basis = Some(Length::Auto);
        }
        "flex-initial" => {
            style.flex_grow = Some(0.0);
            style.flex_shrink = Some(1.0);
            style.flex_basis = Some(Length::Auto);
        }
        "flex-none" => {
            style.flex_grow = Some(0.0);
            style.flex_shrink = Some(0.0);
        }
        "grow" => style.flex_grow = Some(1.0),
        "grow-0" => style.flex_grow = Some(0.0),
        "shrink" => style.flex_shrink = Some(1.0),
        "shrink-0" => style.flex_shrink = Some(0.0),
        "items-start" => style.align_items = Some(AlignItems::FlexStart),
        "items-end" => style.align_items = Some(AlignItems::FlexEnd),
        "items-center" => style.align_items = Some(AlignItems::Center),
        "items-baseline" => style.align_items = Some(AlignItems::Baseline),
        "items-stretch" => style.align_items = Some(AlignItems::Stretch),
        "self-start" => style.align_self = Some(AlignItems::FlexStart),
        "self-end" => style.align_self = Some(AlignItems::FlexEnd),
        "self-center" => style.align_self = Some(AlignItems::Center),
        "self-baseline" => style.align_self = Some(AlignItems::Baseline),
        "self-stretch" => style.align_self = Some(AlignItems::Stretch),
        "justify-start" => style.justify_content = Some(AlignContent::FlexStart),
        "justify-end" => style.justify_content = Some(AlignContent::FlexEnd),
        "justify-center" => style.justify_content = Some(AlignContent::Center),
        "justify-between" => style.justify_content = Some(AlignContent::SpaceBetween),
        "justify-around" => style.justify_content = Some(AlignContent::SpaceAround),
        "justify-evenly" => style.justify_content = Some(AlignContent::SpaceEvenly),
        "justify-stretch" => style.justify_content = Some(AlignContent::Stretch),
        "content-start" => style.align_content = Some(AlignContent::FlexStart),
        "content-end" => style.align_content = Some(AlignContent::FlexEnd),
        "content-center" => style.align_content = Some(AlignContent::Center),
        "content-between" => style.align_content = Some(AlignContent::SpaceBetween),
        "content-around" => style.align_content = Some(AlignContent::SpaceAround),
        "content-evenly" => style.align_content = Some(AlignContent::SpaceEvenly),
        "content-stretch" => style.align_content = Some(AlignContent::Stretch),
        "relative" => style.position = Some(Position::Relative),
        "absolute" => style.position = Some(Position::Absolute),
        "overflow-hidden" => {
            style.overflow.x = Some(Overflow::Hidden);
            style.overflow.y = Some(Overflow::Hidden);
        }
        "overflow-visible" => {
            style.overflow.x = Some(Overflow::Visible);
            style.overflow.y = Some(Overflow::Visible);
        }
        "overflow-clip" => {
            style.overflow.x = Some(Overflow::Clip);
            style.overflow.y = Some(Overflow::Clip);
        }
        "overflow-scroll" => {
            style.overflow.x = Some(Overflow::Scroll);
            style.overflow.y = Some(Overflow::Scroll);
        }
        "overflow-x-hidden" => style.overflow.x = Some(Overflow::Hidden),
        "overflow-y-hidden" => style.overflow.y = Some(Overflow::Hidden),
        "overflow-x-scroll" => style.overflow.x = Some(Overflow::Scroll),
        "overflow-y-scroll" => style.overflow.y = Some(Overflow::Scroll),
        "italic" => style.text.font_style = Some(FontStyle::Italic),
        "not-italic" => style.text.font_style = Some(FontStyle::Normal),
        "underline" => {
            style.text.underline = Some(UnderlineStyle {
                thickness: px(1.0),
                ..Default::default()
            })
        }
        "no-underline" => style.text.underline = None,
        "line-through" => {
            style.text.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.0),
                ..Default::default()
            })
        }
        "truncate" => {
            style.overflow.x = Some(Overflow::Hidden);
            style.overflow.y = Some(Overflow::Hidden);
            style.text.white_space = Some(WhiteSpace::Nowrap);
            style.text.text_overflow = Some(TextOverflow::Truncate(SharedString::new_static("…")));
        }
        "text-ellipsis" => {
            style.text.text_overflow = Some(TextOverflow::Truncate(SharedString::new_static("…")))
        }
        "whitespace-nowrap" => style.text.white_space = Some(WhiteSpace::Nowrap),
        "whitespace-normal" => style.text.white_space = Some(WhiteSpace::Normal),
        "text-left" => style.text.text_align = Some(TextAlign::Left),
        "text-center" => style.text.text_align = Some(TextAlign::Center),
        "text-right" => style.text.text_align = Some(TextAlign::Right),
        "border-solid" => style.border_style = Some(BorderStyle::Solid),
        "border-dashed" => style.border_style = Some(BorderStyle::Dashed),
        _ => return apply_cursor(token, style),
    }
    true
}

fn apply_cursor(token: &str, style: &mut StyleRefinement) -> bool {
    let Some(name) = token.strip_prefix("cursor-") else {
        return false;
    };
    let cursor = match name {
        "default" => CursorStyle::Arrow,
        "pointer" => CursorStyle::PointingHand,
        "text" => CursorStyle::IBeam,
        "move" | "grab" => CursorStyle::OpenHand,
        "grabbing" => CursorStyle::ClosedHand,
        "not-allowed" | "no-drop" => CursorStyle::OperationNotAllowed,
        "crosshair" => CursorStyle::Crosshair,
        "ew-resize" => CursorStyle::ResizeLeftRight,
        "ns-resize" => CursorStyle::ResizeUpDown,
        "col-resize" => CursorStyle::ResizeColumn,
        "row-resize" => CursorStyle::ResizeRow,
        "copy" => CursorStyle::DragCopy,
        "alias" => CursorStyle::DragLink,
        _ => return false,
    };
    style.mouse_cursor = Some(cursor);
    true
}

const SIGNED_PREFIXES: &[&str] = &[
    "inset-x-", "inset-y-", "inset-", "top-", "right-", "bottom-", "left-", "mx-", "my-", "mt-",
    "mr-", "mb-", "ml-", "m-",
];

const UNSIGNED_PREFIXES: &[&str] = &[
    "gap-x-", "gap-y-", "gap-", "px-", "py-", "pt-", "pr-", "pb-", "pl-", "p-", "min-w-", "min-h-",
    "max-w-", "max-h-", "size-", "w-", "h-", "basis-",
];

fn apply_signed(body: &str, negative: bool, style: &mut StyleRefinement) -> bool {
    for prefix in SIGNED_PREFIXES {
        if let Some(value) = body.strip_prefix(prefix) {
            let Some(len) = scale_len(value) else {
                return false;
            };
            let len = if negative { len.negate() } else { len };
            let length = len.length();
            match *prefix {
                "inset-" => {
                    style.inset.top = Some(length);
                    style.inset.right = Some(length);
                    style.inset.bottom = Some(length);
                    style.inset.left = Some(length);
                }
                "inset-x-" => {
                    style.inset.left = Some(length);
                    style.inset.right = Some(length);
                }
                "inset-y-" => {
                    style.inset.top = Some(length);
                    style.inset.bottom = Some(length);
                }
                "top-" => style.inset.top = Some(length),
                "right-" => style.inset.right = Some(length),
                "bottom-" => style.inset.bottom = Some(length),
                "left-" => style.inset.left = Some(length),
                "m-" => {
                    style.margin.top = Some(length);
                    style.margin.right = Some(length);
                    style.margin.bottom = Some(length);
                    style.margin.left = Some(length);
                }
                "mx-" => {
                    style.margin.left = Some(length);
                    style.margin.right = Some(length);
                }
                "my-" => {
                    style.margin.top = Some(length);
                    style.margin.bottom = Some(length);
                }
                "mt-" => style.margin.top = Some(length),
                "mr-" => style.margin.right = Some(length),
                "mb-" => style.margin.bottom = Some(length),
                "ml-" => style.margin.left = Some(length),
                _ => return false,
            }
            return true;
        }
    }
    if negative {
        return false;
    }
    for prefix in UNSIGNED_PREFIXES {
        if let Some(value) = body.strip_prefix(prefix) {
            let Some(len) = scale_len(value).map(Len::non_negative) else {
                return false;
            };
            return apply_unsigned(prefix, len, style);
        }
    }
    false
}

fn apply_unsigned(prefix: &str, len: Len, style: &mut StyleRefinement) -> bool {
    let length = len.length();
    match prefix {
        "w-" => style.size.width = Some(length),
        "h-" => style.size.height = Some(length),
        "size-" => {
            style.size.width = Some(length);
            style.size.height = Some(length);
        }
        "min-w-" => style.min_size.width = Some(length),
        "min-h-" => style.min_size.height = Some(length),
        "max-w-" => style.max_size.width = Some(length),
        "max-h-" => style.max_size.height = Some(length),
        "basis-" => style.flex_basis = Some(length),
        _ => {
            let Some(definite) = len.definite() else {
                return false;
            };
            match prefix {
                "gap-" => {
                    style.gap.width = Some(definite);
                    style.gap.height = Some(definite);
                }
                "gap-x-" => style.gap.width = Some(definite),
                "gap-y-" => style.gap.height = Some(definite),
                "p-" => {
                    style.padding.top = Some(definite);
                    style.padding.right = Some(definite);
                    style.padding.bottom = Some(definite);
                    style.padding.left = Some(definite);
                }
                "px-" => {
                    style.padding.left = Some(definite);
                    style.padding.right = Some(definite);
                }
                "py-" => {
                    style.padding.top = Some(definite);
                    style.padding.bottom = Some(definite);
                }
                "pt-" => style.padding.top = Some(definite),
                "pr-" => style.padding.right = Some(definite),
                "pb-" => style.padding.bottom = Some(definite),
                "pl-" => style.padding.left = Some(definite),
                _ => return false,
            }
        }
    }
    true
}

fn radius(value: &str) -> Option<AbsoluteLength> {
    let pixels = match value {
        "" => 4.0,
        "none" => 0.0,
        "xs" => 2.0,
        "sm" => 3.0,
        "md" => 6.0,
        "lg" => 8.0,
        "xl" => 12.0,
        "2xl" => 16.0,
        "3xl" => 24.0,
        "full" => 9999.0,
        other => {
            return bracketed(other)
                .and_then(arbitrary_len)?
                .non_negative()
                .absolute();
        }
    };
    Some(AbsoluteLength::Pixels(px(pixels)))
}

fn apply_rounded(body: &str, style: &mut StyleRefinement) -> bool {
    let Some(rest) = body.strip_prefix("rounded") else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let corners: &[&str] = &["tl", "tr", "br", "bl", "t", "r", "b", "l"];
    for corner in corners {
        let matched = if rest == *corner {
            Some("")
        } else {
            rest.strip_prefix(corner)
                .and_then(|tail| tail.strip_prefix('-'))
        };
        if let Some(size) = matched {
            let Some(value) = radius(size) else {
                return false;
            };
            let radii = &mut style.corner_radii;
            match *corner {
                "tl" => radii.top_left = Some(value),
                "tr" => radii.top_right = Some(value),
                "br" => radii.bottom_right = Some(value),
                "bl" => radii.bottom_left = Some(value),
                "t" => {
                    radii.top_left = Some(value);
                    radii.top_right = Some(value);
                }
                "r" => {
                    radii.top_right = Some(value);
                    radii.bottom_right = Some(value);
                }
                "b" => {
                    radii.bottom_left = Some(value);
                    radii.bottom_right = Some(value);
                }
                _ => {
                    radii.top_left = Some(value);
                    radii.bottom_left = Some(value);
                }
            }
            return true;
        }
    }
    let Some(value) = radius(rest) else {
        return false;
    };
    let radii = &mut style.corner_radii;
    radii.top_left = Some(value);
    radii.top_right = Some(value);
    radii.bottom_right = Some(value);
    radii.bottom_left = Some(value);
    true
}

fn border_width(value: &str) -> Option<AbsoluteLength> {
    if value.is_empty() {
        return Some(AbsoluteLength::Pixels(px(1.0)));
    }
    if let Some(inner) = bracketed(value) {
        return arbitrary_len(inner)?.non_negative().absolute();
    }
    let pixels = parse_number(value)?;
    sanitize_px(pixels.max(0.0)).map(|pixels| AbsoluteLength::Pixels(px(pixels)))
}

fn apply_border(body: &str, palette: &ThemePalette, style: &mut StyleRefinement) -> bool {
    let Some(rest) = body.strip_prefix("border") else {
        return false;
    };
    let rest = match rest.strip_prefix('-') {
        Some(tail) => tail,
        None if rest.is_empty() => rest,
        None => return false,
    };
    let sides: &[&str] = &["x", "y", "t", "r", "b", "l"];
    for side in sides {
        let matched = if rest == *side {
            Some("")
        } else {
            rest.strip_prefix(side)
                .and_then(|tail| tail.strip_prefix('-'))
        };
        if let Some(value) = matched
            && let Some(width) = border_width(value)
        {
            let widths = &mut style.border_widths;
            match *side {
                "x" => {
                    widths.left = Some(width);
                    widths.right = Some(width);
                }
                "y" => {
                    widths.top = Some(width);
                    widths.bottom = Some(width);
                }
                "t" => widths.top = Some(width),
                "r" => widths.right = Some(width),
                "b" => widths.bottom = Some(width),
                _ => widths.left = Some(width),
            }
            return true;
        }
    }
    if let Some(width) = border_width(rest) {
        let widths = &mut style.border_widths;
        widths.top = Some(width);
        widths.right = Some(width);
        widths.bottom = Some(width);
        widths.left = Some(width);
        return true;
    }
    if let Some(color) = parse_color(rest, palette) {
        style.border_color = Some(color);
        return true;
    }
    false
}

fn text_size(value: &str) -> Option<AbsoluteLength> {
    let size = match value {
        "xs" => 0.75,
        "sm" => 0.875,
        "base" => 1.0,
        "lg" => 1.125,
        "xl" => 1.25,
        "2xl" => 1.5,
        "3xl" => 1.875,
        "4xl" => 2.25,
        _ => return None,
    };
    Some(AbsoluteLength::Rems(rems(size)))
}

fn apply_text(body: &str, palette: &ThemePalette, style: &mut StyleRefinement) -> bool {
    if let Some(value) = body.strip_prefix("text-") {
        if let Some(size) = text_size(value) {
            style.text.font_size = Some(size);
            return true;
        }
        if let Some(color) = parse_color(value, palette) {
            style.text.color = Some(color);
            return true;
        }
        if let Some(inner) = bracketed(value)
            && let Some(size) = arbitrary_len(inner).and_then(|len| len.non_negative().absolute())
        {
            style.text.font_size = Some(size);
            return true;
        }
        return false;
    }
    if let Some(value) = body.strip_prefix("font-") {
        let weight = match value {
            "thin" => FontWeight::THIN,
            "extralight" => FontWeight::EXTRA_LIGHT,
            "light" => FontWeight::LIGHT,
            "normal" => FontWeight::NORMAL,
            "medium" => FontWeight::MEDIUM,
            "semibold" => FontWeight::SEMIBOLD,
            "bold" => FontWeight::BOLD,
            "extrabold" => FontWeight::EXTRA_BOLD,
            "black" => FontWeight::BLACK,
            other => match bracketed(other).and_then(parse_number) {
                Some(weight) => FontWeight(weight.clamp(100.0, 900.0)),
                None => return false,
            },
        };
        style.text.font_weight = Some(weight);
        return true;
    }
    if let Some(value) = body.strip_prefix("leading-") {
        let height: DefiniteLength = match value {
            "none" => relative(1.0),
            "tight" => relative(1.25),
            "snug" => relative(1.375),
            "normal" => relative(1.5),
            "relaxed" => relative(1.625),
            "loose" => relative(2.0),
            other => match (
                bracketed(other).and_then(parse_number),
                bracketed(other).and_then(arbitrary_len),
            ) {
                (Some(multiple), _) => relative(multiple.clamp(0.0, 10.0)),
                (None, Some(Len::Px(pixels))) => px(pixels.max(0.0)).into(),
                (None, Some(Len::Rems(value))) => rems(value.max(0.0)).into(),
                (None, Some(Len::Fraction(value))) => relative(value.max(0.0)),
                _ => return false,
            },
        };
        style.text.line_height = Some(height);
        return true;
    }
    if let Some(value) = body.strip_prefix("line-clamp-") {
        let lines = match bracketed(value).unwrap_or(value).parse::<usize>() {
            Ok(lines) => lines.min(MAX_LINE_CLAMP),
            Err(_) => return false,
        };
        style.text.line_clamp = Some(lines);
        return true;
    }
    false
}

fn shadow(value: &str) -> Option<Vec<BoxShadow>> {
    let layer = |y: f32, blur: f32, spread: f32, alpha: f32| BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    Some(match value {
        "none" => Vec::new(),
        "2xs" => vec![layer(1.0, 0.0, 0.0, 0.05)],
        "xs" => vec![layer(1.0, 2.0, 0.0, 0.05)],
        "" | "sm" => vec![layer(1.0, 3.0, 0.0, 0.1), layer(1.0, 2.0, -1.0, 0.1)],
        "md" => vec![layer(4.0, 6.0, -1.0, 0.1), layer(2.0, 4.0, -2.0, 0.1)],
        "lg" => vec![layer(10.0, 15.0, -3.0, 0.1), layer(4.0, 6.0, -4.0, 0.1)],
        "xl" => vec![layer(20.0, 25.0, -5.0, 0.1), layer(8.0, 10.0, -6.0, 0.1)],
        "2xl" => vec![layer(25.0, 50.0, -12.0, 0.25)],
        _ => return None,
    })
}

fn apply_misc(body: &str, palette: &ThemePalette, style: &mut StyleRefinement) -> bool {
    if let Some(value) = body.strip_prefix("bg-") {
        return match parse_color(value, palette) {
            Some(color) => {
                style.background = Some(color.into());
                true
            }
            None => false,
        };
    }
    if body == "shadow" {
        style.box_shadow = shadow("");
        return true;
    }
    if let Some(value) = body.strip_prefix("shadow-") {
        return match shadow(value) {
            Some(layers) => {
                style.box_shadow = Some(layers);
                true
            }
            None => false,
        };
    }
    if let Some(value) = body.strip_prefix("opacity-") {
        let opacity = match bracketed(value) {
            Some(inner) => match inner.strip_suffix('%') {
                Some(percent) => parse_number(percent).map(|value| value / 100.0),
                None => parse_number(inner),
            },
            None => parse_number(value).map(|value| value / 100.0),
        };
        return match opacity {
            Some(opacity) => {
                style.opacity = Some(opacity.clamp(0.0, 1.0));
                true
            }
            None => false,
        };
    }
    if let Some(value) = body.strip_prefix("aspect-") {
        let ratio = match value {
            "square" => Some(1.0),
            "video" => Some(16.0 / 9.0),
            other => bracketed(other).and_then(|inner| match inner.split_once('/') {
                Some((width, height)) => {
                    let width = parse_number(width)?;
                    let height = parse_number(height)?;
                    (height > 0.0).then(|| width / height)
                }
                None => parse_number(inner),
            }),
        };
        return match ratio {
            Some(ratio) if ratio.is_finite() && ratio > 0.0 => {
                style.aspect_ratio = Some(ratio.min(1000.0));
                true
            }
            _ => false,
        };
    }
    false
}

pub const KEYWORD_TOKENS: &[&str] = &[
    "flex",
    "block",
    "grid",
    "hidden",
    "visible",
    "invisible",
    "flex-row",
    "flex-col",
    "flex-row-reverse",
    "flex-col-reverse",
    "flex-wrap",
    "flex-nowrap",
    "flex-wrap-reverse",
    "flex-1",
    "flex-auto",
    "flex-initial",
    "flex-none",
    "grow",
    "grow-0",
    "shrink",
    "shrink-0",
    "items-start",
    "items-end",
    "items-center",
    "items-baseline",
    "items-stretch",
    "self-start",
    "self-end",
    "self-center",
    "self-baseline",
    "self-stretch",
    "justify-start",
    "justify-end",
    "justify-center",
    "justify-between",
    "justify-around",
    "justify-evenly",
    "justify-stretch",
    "content-start",
    "content-end",
    "content-center",
    "content-between",
    "content-around",
    "content-evenly",
    "content-stretch",
    "relative",
    "absolute",
    "overflow-hidden",
    "overflow-visible",
    "overflow-clip",
    "overflow-scroll",
    "overflow-x-hidden",
    "overflow-y-hidden",
    "overflow-x-scroll",
    "overflow-y-scroll",
    "italic",
    "not-italic",
    "underline",
    "no-underline",
    "line-through",
    "truncate",
    "text-ellipsis",
    "whitespace-nowrap",
    "whitespace-normal",
    "text-left",
    "text-center",
    "text-right",
    "border",
    "border-solid",
    "border-dashed",
    "rounded",
    "shadow",
    "cursor-default",
    "cursor-pointer",
    "cursor-text",
    "cursor-move",
    "cursor-grab",
    "cursor-grabbing",
    "cursor-not-allowed",
    "cursor-no-drop",
    "cursor-crosshair",
    "cursor-ew-resize",
    "cursor-ns-resize",
    "cursor-col-resize",
    "cursor-row-resize",
    "cursor-copy",
    "cursor-alias",
    "text-xs",
    "text-sm",
    "text-base",
    "text-lg",
    "text-xl",
    "text-2xl",
    "text-3xl",
    "text-4xl",
    "font-thin",
    "font-extralight",
    "font-light",
    "font-normal",
    "font-medium",
    "font-semibold",
    "font-bold",
    "font-extrabold",
    "font-black",
    "leading-none",
    "leading-tight",
    "leading-snug",
    "leading-normal",
    "leading-relaxed",
    "leading-loose",
    "aspect-square",
    "aspect-video",
];

pub const SPACING_PREFIXES: &[&str] = &[
    "gap", "gap-x", "gap-y", "p", "px", "py", "pt", "pr", "pb", "pl", "m", "mx", "my", "mt", "mr",
    "mb", "ml", "w", "h", "size", "min-w", "min-h", "max-w", "max-h", "basis", "inset", "inset-x",
    "inset-y", "top", "right", "bottom", "left",
];

pub const NEGATABLE_PREFIXES: &[&str] = &[
    "m", "mx", "my", "mt", "mr", "mb", "ml", "inset", "inset-x", "inset-y", "top", "right",
    "bottom", "left",
];

pub const COLOR_PREFIXES: &[&str] = &["bg", "text", "border"];

pub const RADIUS_SIZES: &[&str] = &["none", "xs", "sm", "md", "lg", "xl", "2xl", "3xl", "full"];

pub const RADIUS_CORNERS: &[&str] = &["t", "r", "b", "l", "tl", "tr", "br", "bl"];

pub const SHADOW_SIZES: &[&str] = &["none", "2xs", "xs", "sm", "md", "lg", "xl", "2xl"];

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Fill;

    fn style(classes: &str) -> CompiledStyle {
        compile(classes, &ThemePalette::dark())
    }

    #[test]
    fn class_string_compiles_every_family() {
        let compiled = style(
            "flex flex-col gap-2 p-4 rounded-lg bg-surface text-sm truncate cursor-pointer hover:bg-surface-hover",
        );
        assert!(compiled.unknown.is_empty(), "{:?}", compiled.unknown);
        let base = &compiled.base;
        assert_eq!(base.display, Some(Display::Flex));
        assert_eq!(base.flex_direction, Some(FlexDirection::Column));
        assert_eq!(base.gap.width, Some(px(8.0).into()));
        assert_eq!(base.padding.left, Some(px(16.0).into()));
        assert_eq!(
            base.corner_radii.top_left,
            Some(AbsoluteLength::Pixels(px(8.0)))
        );
        assert_eq!(
            base.background,
            Some(Fill::from(ThemePalette::dark().get("surface").unwrap()))
        );
        assert_eq!(base.text.font_size, Some(AbsoluteLength::Rems(rems(0.875))));
        assert_eq!(base.text.white_space, Some(WhiteSpace::Nowrap));
        assert_eq!(base.mouse_cursor, Some(CursorStyle::PointingHand));
        assert!(compiled.hover.is_some());
        assert!(compiled.needs_id);
    }

    #[test]
    fn arbitrary_values_cover_units_and_colors() {
        let compiled = style(
            "w-[50%] h-[1.5rem] p-[12] gap-[6px] rounded-[6] bg-[#1e1e2e] text-[rgba(255,0,0,0.5)] border-[hsl(200,50%,50%)] m-auto",
        );
        assert!(compiled.unknown.is_empty(), "{:?}", compiled.unknown);
        let base = &compiled.base;
        assert_eq!(base.size.width, Some(Length::Definite(relative(0.5))));
        assert_eq!(base.size.height, Some(Length::Definite(rems(1.5).into())));
        assert_eq!(base.padding.top, Some(px(12.0).into()));
        assert_eq!(base.gap.height, Some(px(6.0).into()));
        assert_eq!(base.margin.left, Some(Length::Auto));
        let red = base.text.color.expect("text color");
        assert!((red.a - 0.5).abs() < 0.01);
        assert!(base.border_color.is_some());
    }

    #[test]
    fn hostile_values_clamp_or_drop_and_never_panic() {
        let compiled = style(
            "w-[NaN] h-[inf] p-[-999999] rounded-[-5] size-[1e30] gap-[1e999] opacity-[9] text-[-3px] border-[-2] line-clamp-99999999 -m-[1e9]",
        );
        let base = &compiled.base;
        assert!(
            compiled
                .unknown
                .iter()
                .any(|token| token.as_ref() == "w-[NaN]")
        );
        assert!(
            compiled
                .unknown
                .iter()
                .any(|token| token.as_ref() == "h-[inf]")
        );
        assert!(
            compiled
                .unknown
                .iter()
                .any(|token| token.as_ref() == "gap-[1e999]")
        );
        assert_eq!(
            base.size.width,
            Some(Length::Definite(px(MAX_LENGTH_PX).into()))
        );
        assert_eq!(style("w-[NaN]").base.size.width, None);
        assert_eq!(base.padding.left, Some(px(0.0).into()));
        assert_eq!(
            base.corner_radii.top_left,
            Some(AbsoluteLength::Pixels(px(0.0)))
        );
        assert_eq!(
            base.size.height,
            Some(Length::Definite(px(MAX_LENGTH_PX).into()))
        );
        assert_eq!(base.opacity, Some(1.0));
        assert_eq!(base.text.line_clamp, Some(MAX_LINE_CLAMP));
        assert_eq!(
            base.margin.top,
            Some(Length::Definite(px(-MAX_LENGTH_PX).into()))
        );
        for garbage in [
            "",
            "[",
            "]",
            "-",
            "bg-",
            "w-[",
            "p-[]",
            "text-[#zz]",
            "hover:",
            "x:y:z",
            "rounded-q",
        ] {
            let _ = style(garbage);
        }
    }

    #[test]
    fn cache_interns_repeated_strings() {
        let mut cache = StyleCache::new(Arc::new(ThemePalette::dark()));
        let first = cache.get("flex p-2");
        let second = cache.get("flex p-2");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!((cache.hits(), cache.misses()), (1, 1));
        cache.set_palette(Arc::new(ThemePalette::light()));
        assert!(cache.is_empty());
    }

    #[test]
    fn palette_opacity_modifier_and_unknown_tokens() {
        let compiled = style("bg-accent/50 frobnicate dark:bg-surface");
        let accent = ThemePalette::dark().get("accent").unwrap();
        assert_eq!(
            compiled.base.background,
            Some(Fill::from(accent.opacity(0.5)))
        );
        assert_eq!(compiled.unknown.len(), 2);
    }

    #[test]
    fn every_documented_keyword_compiles() {
        for token in KEYWORD_TOKENS {
            assert!(style(token).unknown.is_empty(), "{token} must compile");
        }
        for size in RADIUS_SIZES {
            assert!(style(&format!("rounded-{size}")).unknown.is_empty());
            for corner in RADIUS_CORNERS {
                assert!(
                    style(&format!("rounded-{corner}-{size}"))
                        .unknown
                        .is_empty()
                );
            }
        }
        for size in SHADOW_SIZES {
            assert!(style(&format!("shadow-{size}")).unknown.is_empty());
        }
        for prefix in SPACING_PREFIXES {
            assert!(
                style(&format!("{prefix}-4")).unknown.is_empty(),
                "{prefix}-4"
            );
            assert!(
                style(&format!("{prefix}-[10]")).unknown.is_empty(),
                "{prefix}-[10]"
            );
        }
        for prefix in NEGATABLE_PREFIXES {
            assert!(
                style(&format!("-{prefix}-2")).unknown.is_empty(),
                "-{prefix}-2"
            );
        }
        for token in ThemePalette::TOKENS {
            for prefix in COLOR_PREFIXES {
                assert!(style(&format!("{prefix}-{token}")).unknown.is_empty());
            }
        }
    }
}
