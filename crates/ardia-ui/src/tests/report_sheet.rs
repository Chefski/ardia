use gpui::TestAppContext;

use super::support::Browser;
use crate::mock::HostCall;
use crate::report::state::{ReportCommand, ReportView};

fn open_sheet(cx: &mut TestAppContext) -> Browser {
    let browser = Browser::open(cx);
    browser.host.set_report(Some(ReportView {
        window: Some(browser.window.clone()),
        ..ReportView::default()
    }));
    browser.redraw(cx);
    browser
}

fn commands(browser: &Browser) -> Vec<ReportCommand> {
    browser
        .host
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            HostCall::Report(command) => Some(command),
            _ => None,
        })
        .collect()
}

fn last_description(browser: &Browser) -> Option<String> {
    commands(browser).into_iter().rev().find_map(|c| match c {
        ReportCommand::SetDescription(text) => Some(text),
        _ => None,
    })
}

fn sends(browser: &Browser) -> usize {
    commands(browser)
        .iter()
        .filter(|c| **c == ReportCommand::Send)
        .count()
}

#[gpui::test]
fn return_in_the_description_starts_a_new_line_instead_of_sending(cx: &mut TestAppContext) {
    let browser = open_sheet(cx);
    browser.keys(cx, "tab");
    browser.typed(cx, "Tabs vanish");
    browser.keys(cx, "enter");
    browser.typed(cx, "after a restart");
    browser.keys(cx, "shift-enter");
    browser.typed(cx, "every time");
    assert_eq!(
        last_description(&browser).as_deref(),
        Some("Tabs vanish\nafter a restart\nevery time")
    );
    assert_eq!(
        sends(&browser),
        0,
        "Return never sends from the description"
    );
    browser.keys(cx, "cmd-enter");
    assert_eq!(sends(&browser), 1, "Cmd-Return sends from the description");
}

#[gpui::test]
fn return_in_the_title_still_sends(cx: &mut TestAppContext) {
    let browser = open_sheet(cx);
    browser.typed(cx, "Tabs vanish");
    browser.keys(cx, "enter");
    assert_eq!(sends(&browser), 1);
    assert!(
        commands(&browser).contains(&ReportCommand::SetTitle("Tabs vanish".into())),
        "the title stays one line"
    );
}
