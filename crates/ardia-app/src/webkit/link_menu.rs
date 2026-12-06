#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkCopy {
    pub url: String,
    pub removed_tracker: bool,
}

pub fn link_copy(address: &str) -> Option<LinkCopy> {
    if address.is_empty() {
        return None;
    }
    let url = ardia_state::omnibox::url::clean_url(address);
    let removed_tracker = url != address;
    Some(LinkCopy {
        url,
        removed_tracker,
    })
}

pub fn note_copied(copy: &LinkCopy) {
    ardia_telemetry::counts::count("url_copies_from_webkit_menu");
    if copy.removed_tracker {
        ardia_telemetry::counts::count("url_copies_cleaned");
    }
}

pub fn page_menu_link_copy(address: &str) -> Option<String> {
    let copy = link_copy(address)?;
    if copy.removed_tracker {
        ardia_telemetry::counts::count("url_copies_cleaned");
    }
    Some(copy.url)
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSString;

    pub(crate) fn write_text(text: &str) -> bool {
        unsafe {
            let class = objc2::class!(NSPasteboard);
            let board: Option<Retained<AnyObject>> = msg_send![class, generalPasteboard];
            let Some(board) = board else {
                return false;
            };
            let text = NSString::from_str(text);
            let _: isize = msg_send![&*board, clearContents];
            let url_kind = NSString::from_str("public.url");
            let _: bool = msg_send![&*board, setString: &*text, forType: &*url_kind];
            let text_kind = NSString::from_str("public.utf8-plain-text");
            msg_send![&*board, setString: &*text, forType: &*text_kind]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_link_address_removes_trackers_and_says_so() {
        let copy = link_copy("https://shop.example/item?utm_source=news&id=7").expect("copy");
        assert!(!copy.url.contains("utm_source"), "{}", copy.url);
        assert!(copy.url.contains("id=7"));
        assert!(copy.removed_tracker);
        let plain = link_copy("https://shop.example/item?id=7").expect("copy");
        assert_eq!(plain.url, "https://shop.example/item?id=7");
        assert!(!plain.removed_tracker);
        assert_eq!(link_copy(""), None);
    }

    #[test]
    fn chromium_copy_link_address_asks_the_app_and_gets_the_clean_link() {
        let policy = crate::policy::AppPolicy::new(std::sync::Weak::new(), []);
        let ask = |link: &str| {
            ardia_engine::policy::answer_json(
                &policy,
                &serde_json::json!({"question": "linkToCopy", "tab": 3, "value": link}),
            )
        };
        assert_eq!(
            ask("https://shop.example/item?utm_source=news&id=7&fbclid=abc&gclid=x"),
            Some(serde_json::json!("https://shop.example/item?id=7"))
        );
        assert_eq!(
            ask("https://shop.example/item?id=7"),
            Some(serde_json::json!("https://shop.example/item?id=7"))
        );
        assert_eq!(ask(""), None);
    }
}
