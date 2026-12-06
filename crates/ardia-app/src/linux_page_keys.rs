use ardia_engine::{KeyEvent, KeyEventKind, Modifiers};

fn named_key(key_code: u16) -> Option<String> {
    Some(match key_code {
        0x41..=0x5A => char::from(key_code as u8 + 32).to_string(),
        0x30..=0x39 => char::from(key_code as u8).to_string(),
        0x60..=0x69 => char::from(key_code as u8 - 0x30).to_string(),
        0x08 => "backspace".to_owned(),
        0x09 => "tab".to_owned(),
        0x0D => "enter".to_owned(),
        0x1B => "escape".to_owned(),
        0x20 => "space".to_owned(),
        0x21 => "pageup".to_owned(),
        0x22 => "pagedown".to_owned(),
        0x23 => "end".to_owned(),
        0x24 => "home".to_owned(),
        0x25 => "left".to_owned(),
        0x26 => "up".to_owned(),
        0x27 => "right".to_owned(),
        0x28 => "down".to_owned(),
        0x2E => "delete".to_owned(),
        0x6A => "multiply".to_owned(),
        0x6B => "add".to_owned(),
        0x6D => "subtract".to_owned(),
        0x6E => "decimal".to_owned(),
        0x6F => "divide".to_owned(),
        0x70..=0x87 => format!("f{}", key_code - 0x6F),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        _ => return None,
    })
}

fn typed_key(event: &KeyEvent) -> Option<String> {
    let mut chars = event.characters_ignoring_modifiers.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && !c.is_whitespace() => {
            Some(c.to_lowercase().collect())
        }
        _ => None,
    }
}

fn prefix(modifiers: Modifiers, shift: bool) -> String {
    let mut out = String::with_capacity(20);
    for (on, name) in [
        (modifiers.contains(Modifiers::CONTROL), "ctrl-"),
        (modifiers.contains(Modifiers::OPTION), "alt-"),
        (shift, "shift-"),
        (modifiers.contains(Modifiers::COMMAND), "super-"),
    ] {
        if on {
            out.push_str(name);
        }
    }
    out
}

pub fn keystrokes(event: &KeyEvent) -> Vec<String> {
    if event.kind != KeyEventKind::Down {
        return Vec::new();
    }
    let modifiers = event.modifiers;
    if modifiers.intersection(Modifiers::CONTROL | Modifiers::OPTION | Modifiers::COMMAND)
        == Modifiers::NONE
    {
        return Vec::new();
    }
    let shift = modifiers.contains(Modifiers::SHIFT);
    let mut out: Vec<String> = Vec::with_capacity(3);
    let mut push = |keys: String| {
        if !out.contains(&keys) {
            out.push(keys);
        }
    };
    if let Some(key) = named_key(event.key_code) {
        push(format!("{}{key}", prefix(modifiers, shift)));
    }
    if let Some(key) = typed_key(event) {
        push(format!("{}{key}", prefix(modifiers, shift)));
        if shift && !key.chars().all(|c| c.is_alphanumeric()) {
            push(format!("{}{key}", prefix(modifiers, false)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key_code: u16, characters: &str, modifiers: Modifiers) -> KeyEvent {
        KeyEvent {
            kind: KeyEventKind::Down,
            key_code,
            characters: String::new(),
            characters_ignoring_modifiers: characters.to_owned(),
            modifiers,
            is_repeat: false,
        }
    }

    #[test]
    fn chromium_key_codes_read_as_the_keystrokes_gpui_binds() {
        let ctrl = Modifiers::CONTROL;
        assert_eq!(keystrokes(&press(0x54, "t", ctrl)), ["ctrl-t"]);
        assert_eq!(keystrokes(&press(0x4C, "l", ctrl)), ["ctrl-l"]);
        assert_eq!(keystrokes(&press(0xBC, ",", ctrl)), ["ctrl-,"]);
        assert_eq!(keystrokes(&press(0x09, "\t", ctrl)), ["ctrl-tab"]);
        assert_eq!(
            keystrokes(&press(0x09, "\t", ctrl | Modifiers::SHIFT)),
            ["ctrl-shift-tab"]
        );
        assert_eq!(
            keystrokes(&press(0x54, "T", ctrl | Modifiers::SHIFT)),
            ["ctrl-shift-t"]
        );
        assert_eq!(keystrokes(&press(0x22, "", ctrl)), ["ctrl-pagedown"]);
        assert_eq!(keystrokes(&press(0x31, "1", Modifiers::OPTION)), ["alt-1"]);
        assert_eq!(keystrokes(&press(0x74, "", ctrl)), ["ctrl-f5"]);
        assert_eq!(
            keystrokes(&press(0x4B, "k", Modifiers::COMMAND)),
            ["super-k"]
        );
    }

    #[test]
    fn a_shifted_symbol_also_reads_as_the_symbol_it_types() {
        let keys = keystrokes(&press(0xBC, "<", Modifiers::CONTROL | Modifiers::SHIFT));
        assert_eq!(keys, ["ctrl-shift-,", "ctrl-shift-<", "ctrl-<"]);
    }

    #[test]
    fn typing_releases_and_unknown_keys_give_nothing() {
        assert!(keystrokes(&press(0x54, "t", Modifiers::NONE)).is_empty());
        assert!(keystrokes(&press(0x54, "T", Modifiers::SHIFT)).is_empty());
        let mut released = press(0x54, "t", Modifiers::CONTROL);
        released.kind = KeyEventKind::Up;
        assert!(keystrokes(&released).is_empty());
        assert!(keystrokes(&press(0xE5, "", Modifiers::CONTROL)).is_empty());
    }
}
