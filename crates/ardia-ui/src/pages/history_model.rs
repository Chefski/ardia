use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use ardia_state::history::{History, HistoryEntry};
use ardia_state::omnibox::url::{app_url_origin, display_host, display_url, host_of};
use chrono::{Datelike, Local, LocalResult, NaiveDate, TimeZone, Timelike};

pub const ROW_HEIGHT: f32 = 38.0;
pub const DAY_HEADER: f32 = 44.0;
pub const MANY_LINKS: usize = 15;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn local_date(ms: i64) -> Option<NaiveDate> {
    match Local.timestamp_millis_opt(ms) {
        LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => Some(at.date_naive()),
        LocalResult::None => None,
    }
}

pub fn day_start(ms: i64) -> i64 {
    let Some(date) = local_date(ms) else {
        return ms;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(ms, |at| at.timestamp_millis())
}

fn next_day_start(start: i64) -> i64 {
    let Some(next) = local_date(start).and_then(|date| date.succ_opt()) else {
        return start + 86_400_000;
    };
    next.and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(start + 86_400_000, |at| at.timestamp_millis())
}

pub fn day_label(start: i64, now: i64) -> String {
    let Some(date) = local_date(start) else {
        return String::new();
    };
    let full = format!(
        "{}, {} {}, {}",
        DAYS[date.weekday().num_days_from_sunday() as usize],
        MONTHS[date.month0() as usize],
        date.day(),
        date.year()
    );
    let today = day_start(now);
    if start == today {
        format!("Today – {full}")
    } else if start == day_start(today - 1) {
        format!("Yesterday – {full}")
    } else {
        full
    }
}

pub fn time_label(ms: i64) -> String {
    let at = match Local.timestamp_millis_opt(ms) {
        LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => at,
        LocalResult::None => return String::new(),
    };
    let hour = at.hour();
    let twelve = if hour % 12 == 0 { 12 } else { hour % 12 };
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{twelve}:{:02} {half}", at.minute())
}

pub fn host_label(url: &str) -> String {
    if let Some(origin) = app_url_origin(url) {
        return origin;
    }
    let host = display_host(&host_of(url));
    if host.is_empty() {
        url.to_owned()
    } else {
        host
    }
}

pub fn query_words(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn contains_ignore_ascii_case(haystack: &str, needle_lower_ascii: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower_ascii.as_bytes();
    let Some((&first, rest)) = n.split_first() else {
        return true;
    };
    let Some(limit) = h.len().checked_sub(n.len()) else {
        return false;
    };
    let first_upper = first.to_ascii_uppercase();
    let mut i = 0;
    while i <= limit {
        let b = h[i];
        if b == first || b == first_upper {
            let mut matched = true;
            let mut j = 0;
            while j < rest.len() {
                if h[i + 1 + j].to_ascii_lowercase() != rest[j] {
                    matched = false;
                    break;
                }
                j += 1;
            }
            if matched {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn push_lowercase(text: &str, buf: &mut String) {
    if text.is_ascii() {
        let start = buf.len();
        buf.push_str(text);
        buf[start..].make_ascii_lowercase();
    } else {
        buf.push_str(&text.to_lowercase());
    }
}

fn field_matches_word(
    field: &str,
    word: &str,
    word_ascii: bool,
    check_punycode: bool,
    scratch: &mut String,
) -> bool {
    if word_ascii && field.is_ascii() {
        if contains_ignore_ascii_case(field, word) {
            return true;
        }
    } else {
        scratch.clear();
        push_lowercase(field, scratch);
        if scratch.contains(word) {
            return true;
        }
    }
    if check_punycode && contains_ignore_ascii_case(field, "xn--") {
        let displayed = display_url(field);
        if word_ascii && displayed.is_ascii() {
            if contains_ignore_ascii_case(&displayed, word) {
                return true;
            }
        } else {
            scratch.clear();
            push_lowercase(&displayed, scratch);
            if scratch.contains(word) {
                return true;
            }
        }
    }
    false
}

fn matches_words(
    words: &[(String, bool)],
    fields: &[&str],
    check_punycode: bool,
    scratch: &mut String,
) -> bool {
    words.iter().all(|(word, word_ascii)| {
        fields
            .iter()
            .any(|field| field_matches_word(field, word, *word_ascii, check_punycode, scratch))
    })
}

pub fn search_text(fields: &[&str]) -> String {
    let cap = fields.iter().map(|field| field.len() + 1).sum();
    let mut out = String::with_capacity(cap);
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        push_lowercase(field, &mut out);
        if contains_ignore_ascii_case(field, "xn--") {
            out.push(' ');
            let displayed = display_url(field);
            push_lowercase(&displayed, &mut out);
        }
    }
    out
}

pub fn matches_query(query: &str, fields: &[&str]) -> bool {
    let words: Vec<(String, bool)> = query_words(query)
        .into_iter()
        .map(|word| {
            let ascii = word.is_ascii();
            (word, ascii)
        })
        .collect();
    if words.is_empty() {
        return true;
    }
    let mut scratch = String::new();
    matches_words(&words, fields, true, &mut scratch)
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryRow {
    pub url: String,
    pub title: String,
    pub favicon: Option<String>,
    pub last_visit: i64,
    pub day: usize,
    pub first: bool,
    pub last: bool,
}

impl AsRef<str> for HistoryRow {
    fn as_ref(&self) -> &str {
        &self.url
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HistoryItem {
    Day(usize),
    Row(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistoryLayout {
    pub days: Vec<String>,
    pub rows: Vec<HistoryRow>,
    pub items: Vec<HistoryItem>,
}

impl HistoryLayout {
    pub fn urls(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.url.clone()).collect()
    }

    pub fn item_of(&self, url: &str) -> Option<usize> {
        self.items
            .iter()
            .position(|item| matches!(item, HistoryItem::Row(at) if self.rows[*at].url == url))
    }
}

#[derive(Clone, Default)]
pub struct HistoryIndex {
    history: Option<Arc<History>>,
    order: Vec<usize>,
    has_punycode: bool,
}

impl HistoryIndex {
    pub fn matches(&self, history: Option<&Arc<History>>) -> bool {
        match (&self.history, history) {
            (Some(cached), Some(incoming)) => Arc::ptr_eq(cached, incoming),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn sync(&mut self, history: Option<&Arc<History>>) {
        if self.matches(history) {
            return;
        }
        self.history = history.cloned();
        self.order.clear();
        self.has_punycode = false;
        let Some(history) = self.history.as_deref() else {
            return;
        };
        let mut keyed: Vec<(i64, usize)> = Vec::with_capacity(history.len());
        for (ix, entry) in history.entries().enumerate() {
            if !self.has_punycode
                && (contains_ignore_ascii_case(&entry.url, "xn--")
                    || contains_ignore_ascii_case(&entry.title, "xn--"))
            {
                self.has_punycode = true;
            }
            keyed.push((entry.last_visit, ix));
        }
        keyed.sort_by_key(|&(last_visit, _)| std::cmp::Reverse(last_visit));
        self.order.reserve(keyed.len());
        self.order.extend(keyed.into_iter().map(|(_, ix)| ix));
    }

    pub fn layout(&self, query: &str, now: i64) -> HistoryLayout {
        let Some(history) = self.history.as_deref() else {
            return HistoryLayout::default();
        };
        let raw: Vec<&HistoryEntry> = history.entries().collect();
        layout_history_iter(
            self.order.iter().filter_map(|&ix| raw.get(ix).copied()),
            self.order.len(),
            query,
            now,
            self.has_punycode,
        )
    }
}

pub fn entries_newest_first(history: Option<&History>) -> Vec<&HistoryEntry> {
    let Some(history) = history else {
        return Vec::new();
    };
    let mut entries: Vec<&HistoryEntry> = history.entries().collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_visit));
    entries
}

pub fn layout_history(entries: &[&HistoryEntry], query: &str, now: i64) -> HistoryLayout {
    layout_history_iter(entries.iter().copied(), entries.len(), query, now, true)
}

fn layout_history_iter<'a>(
    entries: impl Iterator<Item = &'a HistoryEntry>,
    expected: usize,
    query: &str,
    now: i64,
    check_punycode: bool,
) -> HistoryLayout {
    let words: Vec<(String, bool)> = query_words(query)
        .into_iter()
        .map(|word| {
            let ascii = word.is_ascii();
            (word, ascii)
        })
        .collect();
    let mut layout = HistoryLayout::default();
    if words.is_empty() {
        layout.rows.reserve(expected);
        layout.items.reserve(expected);
    }
    let mut scratch = String::new();
    let (mut from, mut to) = (i64::MAX, i64::MIN);
    for entry in entries {
        if !words.is_empty()
            && !matches_words(
                &words,
                &[&entry.title, &entry.url],
                check_punycode,
                &mut scratch,
            )
        {
            continue;
        }
        let first = entry.last_visit < from || entry.last_visit >= to;
        if first {
            from = day_start(entry.last_visit);
            to = next_day_start(from);
            if let Some(previous) = layout.rows.last_mut() {
                previous.last = true;
            }
            layout.days.push(day_label(from, now));
            layout.items.push(HistoryItem::Day(layout.days.len() - 1));
        }
        layout.items.push(HistoryItem::Row(layout.rows.len()));
        layout.rows.push(HistoryRow {
            url: entry.url.clone(),
            title: entry.title.clone(),
            favicon: entry.favicon.clone(),
            last_visit: entry.last_visit,
            day: layout.days.len() - 1,
            first,
            last: false,
        });
    }
    if let Some(previous) = layout.rows.last_mut() {
        previous.last = true;
    }
    layout
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowSelection {
    pub selected: BTreeSet<String>,
    pub anchor: Option<String>,
    pub cursor: Option<String>,
}

fn index_of<S: AsRef<str>>(urls: &[S], url: &str) -> Option<usize> {
    urls.iter().position(|known| known.as_ref() == url)
}

fn range_of<S: AsRef<str>>(urls: &[S], from: usize, to: usize) -> &[S] {
    &urls[from.min(to)..=from.max(to)]
}

fn moved_range<S: AsRef<str>>(
    urls: &[S],
    s: &RowSelection,
    anchor: &str,
    to: usize,
) -> RowSelection {
    let from = index_of(urls, anchor).unwrap_or(to);
    let end = s
        .cursor
        .as_deref()
        .and_then(|cursor| index_of(urls, cursor))
        .unwrap_or(from);
    let mut selected = s.selected.clone();
    for url in range_of(urls, from, end) {
        selected.remove(url.as_ref());
    }
    for url in range_of(urls, from, to) {
        selected.insert(url.as_ref().to_owned());
    }
    RowSelection {
        selected,
        anchor: Some(anchor.to_owned()),
        cursor: Some(urls[to].as_ref().to_owned()),
    }
}

pub fn toggled_row<S: AsRef<str>>(
    urls: &[S],
    s: &RowSelection,
    url: &str,
    shift: bool,
) -> RowSelection {
    let to = index_of(urls, url);
    if shift
        && let (Some(anchor), Some(to)) = (
            s.anchor.as_deref().filter(|a| index_of(urls, a).is_some()),
            to,
        )
    {
        return moved_range(urls, s, anchor, to);
    }
    let mut selected = s.selected.clone();
    if !selected.remove(url) {
        selected.insert(url.to_owned());
    }
    let anchor = (!selected.is_empty()).then(|| url.to_owned());
    RowSelection {
        selected,
        anchor,
        cursor: Some(url.to_owned()),
    }
}

pub fn moved_cursor<S: AsRef<str>>(
    urls: &[S],
    s: &RowSelection,
    step: i32,
    extend: bool,
) -> RowSelection {
    if urls.is_empty() {
        return s.clone();
    }
    let at = s
        .cursor
        .as_deref()
        .and_then(|cursor| index_of(urls, cursor));
    let index = match at {
        None if step > 0 => 0,
        None => urls.len() - 1,
        Some(at) => (at as i64 + i64::from(step)).clamp(0, urls.len() as i64 - 1) as usize,
    };
    let cursor = urls[index].as_ref().to_owned();
    if !extend {
        return RowSelection {
            selected: s.selected.clone(),
            anchor: Some(cursor.clone()),
            cursor: Some(cursor),
        };
    }
    let anchor = s
        .anchor
        .clone()
        .filter(|anchor| index_of(urls, anchor).is_some())
        .or_else(|| at.map(|at| urls[at].as_ref().to_owned()))
        .unwrap_or_else(|| cursor.clone());
    let base = if Some(&anchor) == s.anchor.as_ref() {
        s.clone()
    } else {
        RowSelection {
            cursor: Some(anchor.clone()),
            ..s.clone()
        }
    };
    moved_range(urls, &base, &anchor, index)
}

pub fn toggled_cursor<S: AsRef<str>>(urls: &[S], s: &RowSelection) -> RowSelection {
    match s.cursor.as_deref().filter(|c| index_of(urls, c).is_some()) {
        Some(cursor) => toggled_row(urls, s, cursor, false),
        None => s.clone(),
    }
}

pub fn all_rows<S: AsRef<str>>(urls: &[S], s: &RowSelection) -> RowSelection {
    RowSelection {
        selected: urls.iter().map(|url| url.as_ref().to_owned()).collect(),
        ..s.clone()
    }
}

pub fn shown_rows<S: AsRef<str>>(urls: &[S], s: &RowSelection) -> RowSelection {
    if s.selected.is_empty() {
        return RowSelection {
            selected: BTreeSet::new(),
            anchor: s.anchor.clone().filter(|url| index_of(urls, url).is_some()),
            cursor: s.cursor.clone().filter(|url| index_of(urls, url).is_some()),
        };
    }
    let visible: HashSet<&str> = urls.iter().map(AsRef::as_ref).collect();
    RowSelection {
        selected: s
            .selected
            .iter()
            .filter(|url| visible.contains(url.as_str()))
            .cloned()
            .collect(),
        anchor: s
            .anchor
            .clone()
            .filter(|url| visible.contains(url.as_str())),
        cursor: s
            .cursor
            .clone()
            .filter(|url| visible.contains(url.as_str())),
    }
}

pub fn without_rows<S: AsRef<str>>(s: &RowSelection, urls: &[S]) -> RowSelection {
    if s.selected.is_empty() || urls.is_empty() {
        return s.clone();
    }
    let removed: HashSet<&str> = urls.iter().map(AsRef::as_ref).collect();
    let selected: BTreeSet<String> = s
        .selected
        .iter()
        .filter(|url| !removed.contains(url.as_str()))
        .cloned()
        .collect();
    let anchor = s
        .anchor
        .clone()
        .filter(|url| !selected.is_empty() && !removed.contains(url.as_str()));
    RowSelection {
        selected,
        anchor,
        cursor: s.cursor.clone(),
    }
}

pub fn cleared(s: &RowSelection) -> RowSelection {
    RowSelection {
        selected: BTreeSet::new(),
        anchor: None,
        cursor: s.cursor.clone(),
    }
}

pub fn searched_rows<S: AsRef<str>>(urls: &[S], s: &RowSelection) -> RowSelection {
    RowSelection {
        anchor: None,
        ..shown_rows(urls, s)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowMenuItem {
    OpenInNewTab,
    OpenInSplitView,
    OpenInNewWindow,
    OpenInIncognitoWindow,
    OpenAllInNewTabs,
    OpenAllInNewWindow,
    OpenAllInIncognitoWindow,
    CopyLink,
    CopyLinkAsMarkdown,
    MoreFromThisSite,
    Remove,
}

pub fn history_row_menu(count: usize, alternate: bool) -> Vec<Vec<(RowMenuItem, String)>> {
    let copy = if alternate {
        (
            RowMenuItem::CopyLinkAsMarkdown,
            if count == 1 {
                "Copy Link as Markdown".to_owned()
            } else {
                format!("Copy {count} Links as Markdown")
            },
        )
    } else {
        (
            RowMenuItem::CopyLink,
            if count == 1 {
                "Copy Link".to_owned()
            } else {
                format!("Copy {count} Links")
            },
        )
    };
    if count > 1 {
        return vec![
            vec![
                (
                    RowMenuItem::OpenAllInNewTabs,
                    format!("Open {count} in New Tabs"),
                ),
                (
                    RowMenuItem::OpenAllInNewWindow,
                    format!("Open {count} in New Window"),
                ),
                (
                    RowMenuItem::OpenAllInIncognitoWindow,
                    format!("Open {count} in Incognito Window"),
                ),
            ],
            vec![copy],
            vec![(
                RowMenuItem::Remove,
                format!("Remove {count} Pages from History…"),
            )],
        ];
    }
    vec![
        vec![
            (RowMenuItem::OpenInNewTab, "Open in New Tab".to_owned()),
            (
                RowMenuItem::OpenInSplitView,
                "Open in Split View".to_owned(),
            ),
            (RowMenuItem::OpenInNewWindow, "New Window".to_owned()),
            (
                RowMenuItem::OpenInIncognitoWindow,
                "Incognito Window".to_owned(),
            ),
        ],
        vec![
            copy,
            (
                RowMenuItem::MoreFromThisSite,
                "More from This Site".to_owned(),
            ),
        ],
        vec![(RowMenuItem::Remove, "Remove from History".to_owned())],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, title: &str, at: i64) -> HistoryEntry {
        HistoryEntry {
            url: url.into(),
            title: title.into(),
            favicon: None,
            visits: 1,
            last_visit: at,
            visit_times: vec![at],
        }
    }

    fn urls(list: &[&str]) -> Vec<String> {
        list.iter().map(|url| (*url).to_owned()).collect()
    }

    #[test]
    fn labels_read_like_the_old_app() {
        let noon = Local
            .with_ymd_and_hms(2026, 11, 26, 12, 5, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(time_label(noon), "12:05 PM");
        let morning = noon - 3 * 3_600_000;
        assert_eq!(time_label(morning), "9:05 AM");
        let start = day_start(noon);
        assert_eq!(
            day_label(start, noon),
            "Today – Thursday, November 26, 2026"
        );
        let yesterday = day_start(start - 1);
        assert_eq!(
            day_label(yesterday, noon),
            "Yesterday – Wednesday, November 25, 2026"
        );
        assert_eq!(
            day_label(day_start(yesterday - 1), noon),
            "Tuesday, November 24, 2026"
        );
        assert_eq!(host_label("https://www.example.com/a"), "example.com");
        assert_eq!(host_label("ardia://settings/tabs"), "ardia://settings");
        assert_eq!(host_label("mailto:x"), "mailto:x");
    }

    #[test]
    fn history_groups_by_day_and_filters_every_word() {
        let noon = Local
            .with_ymd_and_hms(2026, 11, 26, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let list = [
            entry("https://a.example/", "Rust Book", noon),
            entry("https://b.example/", "GPUI notes", noon - 3_600_000),
            entry("https://c.example/", "Rust Blog", noon - 86_400_000),
        ];
        let refs: Vec<&HistoryEntry> = list.iter().collect();
        let layout = layout_history(&refs, "", noon);
        assert_eq!(layout.days.len(), 2);
        assert_eq!(layout.items.len(), 5);
        assert!(layout.rows[0].first && !layout.rows[0].last);
        assert!(layout.rows[1].last && layout.rows[2].first && layout.rows[2].last);
        let found = layout_history(&refs, "rust  BLOG", noon);
        assert_eq!(found.urls(), urls(&["https://c.example/"]));
        assert_eq!(found.item_of("https://c.example/"), Some(1));
        assert!(layout_history(&refs, "nothing", noon).rows.is_empty());
    }

    #[test]
    fn selection_follows_clicks_shift_and_keys() {
        let all = urls(&["a", "b", "c", "d"]);
        let s = toggled_row(&all, &RowSelection::default(), "b", false);
        let s = toggled_row(&all, &s, "d", true);
        assert_eq!(s.selected, urls(&["b", "c", "d"]).into_iter().collect());
        let s = toggled_row(&all, &s, "c", true);
        assert_eq!(s.selected, urls(&["b", "c"]).into_iter().collect());
        let s = moved_cursor(&all, &RowSelection::default(), 1, false);
        assert_eq!(s.cursor.as_deref(), Some("a"));
        let s = moved_cursor(&all, &s, 1, true);
        assert_eq!(s.selected, urls(&["a", "b"]).into_iter().collect());
        let s = toggled_cursor(&all, &s);
        assert_eq!(s.selected, urls(&["a"]).into_iter().collect());
        let s = all_rows(&all, &s);
        assert_eq!(s.selected.len(), 4);
        let s = shown_rows(&urls(&["a", "c"]), &s);
        assert_eq!(s.selected, urls(&["a", "c"]).into_iter().collect());
        assert_eq!(s.cursor, None);
        let s = without_rows(&s, &urls(&["a"]));
        assert_eq!(s.selected, urls(&["c"]).into_iter().collect());
    }

    #[test]
    fn shift_ranges_grow_shrink_and_flip_around_the_anchor() {
        let all = urls(&["a", "b", "c", "d", "e", "f"]);
        let set = |list: &[&str]| -> BTreeSet<String> { urls(list).into_iter().collect() };
        let s = toggled_row(&all, &RowSelection::default(), "d", false);
        let s = toggled_row(&all, &s, "a", true);
        assert_eq!(s.selected, set(&["a", "b", "c", "d"]));
        assert_eq!(s.anchor.as_deref(), Some("d"));
        let s = toggled_row(&all, &s, "c", true);
        assert_eq!(s.selected, set(&["c", "d"]));
        let s = toggled_row(&all, &s, "f", true);
        assert_eq!(s.selected, set(&["d", "e", "f"]));
        assert_eq!(s.anchor.as_deref(), Some("d"));
        let s = toggled_row(&all, &s, "b", false);
        assert_eq!(s.anchor.as_deref(), Some("b"));
        let s = toggled_row(&all, &s, "a", true);
        assert_eq!(s.selected, set(&["a", "b", "d", "e", "f"]));
    }

    #[test]
    fn clearing_or_searching_forgets_the_anchor() {
        let all = urls(&["a", "b", "c", "d"]);
        let set = |list: &[&str]| -> BTreeSet<String> { urls(list).into_iter().collect() };
        let s = toggled_row(&all, &RowSelection::default(), "a", false);
        let s = cleared(&s);
        assert!(s.selected.is_empty());
        assert_eq!(s.anchor, None);
        assert_eq!(s.cursor.as_deref(), Some("a"));
        let s = toggled_row(&all, &s, "c", true);
        assert_eq!(s.selected, set(&["c"]));

        let s = toggled_row(&all, &RowSelection::default(), "a", false);
        let s = searched_rows(&urls(&["a", "c", "d"]), &s);
        assert_eq!(s.selected, set(&["a"]));
        assert_eq!(s.anchor, None);
        let s = toggled_row(&urls(&["a", "c", "d"]), &s, "d", true);
        assert_eq!(s.selected, set(&["a", "d"]));

        let s = toggled_row(&all, &RowSelection::default(), "b", false);
        let s = toggled_row(&all, &s, "c", true);
        let s = without_rows(&s, &urls(&["b"]));
        assert_eq!(s.selected, set(&["c"]));
        assert_eq!(s.anchor, None);
        let s = without_rows(&toggled_row(&all, &s, "d", false), &urls(&["c", "d"]));
        assert!(s.selected.is_empty());
        assert_eq!(s.anchor, None);
    }

    #[test]
    fn unchecking_the_last_row_forgets_the_anchor() {
        let all = urls(&["a", "b", "c", "d"]);
        let set = |list: &[&str]| -> BTreeSet<String> { urls(list).into_iter().collect() };
        let s = toggled_row(&all, &RowSelection::default(), "a", false);
        let s = toggled_row(&all, &s, "a", false);
        assert!(s.selected.is_empty());
        assert_eq!(s.anchor, None);
        assert_eq!(s.cursor.as_deref(), Some("a"));
        let s = toggled_row(&all, &s, "d", true);
        assert_eq!(s.selected, set(&["d"]));
        let s = toggled_cursor(
            &all,
            &toggled_row(&all, &RowSelection::default(), "b", false),
        );
        assert!(s.selected.is_empty());
        assert_eq!(s.anchor, None);
    }

    #[test]
    fn menus_match_the_old_app() {
        let one = history_row_menu(1, false);
        assert_eq!(one[0][0].1, "Open in New Tab");
        assert_eq!(one[1][1].1, "More from This Site");
        assert_eq!(one[2][0].1, "Remove from History");
        let many = history_row_menu(3, false);
        assert_eq!(many[0][0].1, "Open 3 in New Tabs");
        assert_eq!(many[1][0].1, "Copy 3 Links");
        assert_eq!(many[2][0].1, "Remove 3 Pages from History…");
        assert_eq!(history_row_menu(1, true)[1][0].1, "Copy Link as Markdown");
    }

    #[test]
    fn history_index_matches_layout_history_for_unicode_and_punycode() {
        let noon = Local
            .with_ymd_and_hms(2026, 11, 26, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let history = Arc::new(History::from_entries([
            entry("https://older.example/", "Older Docs", noon - 90_000_000),
            entry(
                "https://xn--mnchen-3ya.de/guide",
                "Travel Guide",
                noon - 10_000,
            ),
            entry("https://tr.example/", "İSTANBUL Notes", noon),
            entry("https://rust.example/", "Rust Book", noon - 5_000),
        ]));
        let mut index = HistoryIndex::default();
        assert!(!index.matches(Some(&history)));
        index.sync(Some(&history));
        assert!(index.matches(Some(&history)));

        let expected_entries = entries_newest_first(Some(&history));
        for query in [
            "",
            "rust book",
            "münchen",
            "münchen guide",
            "xn--mnchen",
            "istanbul",
            "i",
            "nomatch",
        ] {
            let expected = layout_history(&expected_entries, query, noon);
            let actual = index.layout(query, noon);
            assert_eq!(actual, expected, "query={query:?}");
        }
        assert_eq!(index.layout("münchen", noon).rows.len(), 1);
        assert_eq!(index.layout("i\u{0307}stanbul", noon).rows.len(), 1);
        assert!(matches_query("münchen", &["https://xn--mnchen-3ya.de/"]));
        assert!(matches_query("i", &["İSTANBUL"]));
    }

    #[test]
    fn greek_final_sigma_matches_history_and_downloads() {
        let noon = Local
            .with_ymd_and_hms(2026, 11, 26, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let history = Arc::new(History::from_entries([
            entry("https://el.example/os", "ΟΣ", noon),
            entry(
                "https://el.example/kosmos",
                "ΕΛΛΗΝΙΚΟΣ ΚΟΣΜΟΣ",
                noon - 1_000,
            ),
            entry("https://other.example/", "Other Page", noon - 2_000),
        ]));
        let mut index = HistoryIndex::default();
        index.sync(Some(&history));
        let expected_entries = entries_newest_first(Some(&history));

        for (query, expected_urls) in [
            (
                "ΟΣ",
                vec!["https://el.example/os", "https://el.example/kosmos"],
            ),
            (
                "ος",
                vec!["https://el.example/os", "https://el.example/kosmos"],
            ),
            ("ΚΟΣΜΟΣ", vec!["https://el.example/kosmos"]),
            ("κοσμος", vec!["https://el.example/kosmos"]),
        ] {
            let expected = layout_history(&expected_entries, query, noon);
            let actual = index.layout(query, noon);
            assert_eq!(actual, expected, "query={query:?}");
            assert_eq!(actual.urls(), urls(&expected_urls), "query={query:?}");
        }

        assert_eq!(search_text(&["ΟΣ"]), "ος");
        assert_eq!(search_text(&["ΚΟΣΜΟΣ"]), "κοσμος");
        assert!(matches_query(
            "ΟΣ",
            &["ΟΣ_2026.pdf", "https://el.example/download"]
        ));
        assert!(matches_query(
            "ος",
            &["ΟΣ_2026.pdf", "https://el.example/download"]
        ));
        assert!(matches_query(
            "ΚΟΣΜΟΣ",
            &["ΚΟΣΜΟΣ 2026.pdf", "https://el.example/download"]
        ));
        assert!(matches_query(
            "κοσμος",
            &["ΚΟΣΜΟΣ 2026.pdf", "https://el.example/download"]
        ));
    }

    #[test]
    fn shown_rows_and_without_rows_handle_hundred_thousand_selected_rows() {
        let rows: Vec<HistoryRow> = (0..100_000)
            .map(|i| HistoryRow {
                url: format!("https://site{}.example/{i}", i % 200),
                title: format!("Page {i}"),
                favicon: None,
                last_visit: 1_700_000_000_000 - i as i64,
                day: 0,
                first: i == 0,
                last: i == 99_999,
            })
            .collect();
        let mut selected = moved_cursor(&rows, &RowSelection::default(), 1, false);
        assert_eq!(selected.cursor.as_deref(), Some(rows[0].url.as_str()));
        selected = all_rows(&rows, &selected);
        assert_eq!(selected.selected.len(), 100_000);

        let even: Vec<&HistoryRow> = rows.iter().step_by(2).collect();
        let even_urls: Vec<String> = even.iter().map(|r| r.url.clone()).collect();
        let kept = shown_rows(&even_urls, &selected);
        assert_eq!(kept.selected.len(), 50_000);
        assert_eq!(kept.cursor.as_deref(), Some(rows[0].url.as_str()));

        let drop_half: Vec<String> = even_urls.iter().step_by(2).cloned().collect();
        let remaining = without_rows(&kept, &drop_half);
        assert_eq!(remaining.selected.len(), 25_000);
    }
}
