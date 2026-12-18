//! M2 input: browser events arrive as the query string of `POST /input` and become
//! `xdotool` arguments. Parsing is pure so it is tested without an X server.

use std::process::Command;

#[derive(Debug, PartialEq)]
pub enum InputEvent {
    /// Move the pointer to screen pixel (x, y), then press and release X button 1..=3.
    Click { x: u32, y: u32, button: u8 },
    /// An X keysym, optionally with modifiers: `Return`, `ctrl+c`, `alt+Left`.
    Key(String),
    /// One printable character to type.
    Char(char),
}

/// Parses `t=click&x=10&y=20&b=1`, `t=key&k=ctrl+c` or `t=char&c=97` (decimal code point).
pub fn parse_input(query: &str) -> Result<InputEvent, String> {
    let get = |name: &str| {
        query
            .split('&')
            .find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name))
            .map(|(_, v)| v)
            .ok_or_else(|| format!("missing `{name}`"))
    };
    let num = |name: &str| {
        get(name)?
            .parse::<u32>()
            .map_err(|_| format!("`{name}` is not a number"))
    };
    match get("t")? {
        "click" => {
            let button = num("b")?;
            if !(1..=3).contains(&button) {
                return Err("`b` must be 1, 2 or 3".into());
            }
            Ok(InputEvent::Click {
                x: num("x")?,
                y: num("y")?,
                button: button as u8,
            })
        }
        "key" => {
            let k = get("k")?;
            // Keysyms and xdotool's `+` combos only; this also rules out a leading `-` option.
            let ok = !k.is_empty()
                && k.len() <= 64
                && k.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '+');
            if !ok {
                return Err("`k` is not a keysym".into());
            }
            Ok(InputEvent::Key(k.to_string()))
        }
        "char" => char::from_u32(num("c")?)
            .filter(|c| !c.is_control())
            .map(InputEvent::Char)
            .ok_or_else(|| "`c` is not a printable character".into()),
        other => Err(format!("unknown event type `{other}`")),
    }
}

/// The xdotool argv for one event.
pub fn xdotool_args(ev: &InputEvent) -> Vec<String> {
    match ev {
        InputEvent::Click { x, y, button } => vec![
            "mousemove".into(),
            x.to_string(),
            y.to_string(),
            "click".into(),
            button.to_string(),
        ],
        InputEvent::Key(k) => vec!["key".into(), "--".into(), k.clone()],
        InputEvent::Char(c) => vec!["type".into(), "--".into(), c.to_string()],
    }
}

/// Runs xdotool for the event. X11 only; Wayland (ydotool) is the next M2 step.
pub fn inject(ev: &InputEvent) -> Result<(), String> {
    let out = Command::new("xdotool")
        .args(xdotool_args(ev))
        .output()
        .map_err(|e| format!("xdotool: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "xdotool failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_click() {
        assert_eq!(
            parse_input("t=click&x=10&y=20&b=3"),
            Ok(InputEvent::Click {
                x: 10,
                y: 20,
                button: 3
            })
        );
        assert!(parse_input("t=click&x=10&y=20&b=4").is_err());
        assert!(parse_input("t=click&x=-1&y=20&b=1").is_err());
        assert!(parse_input("t=click&x=1&b=1").is_err());
    }

    #[test]
    fn parses_keys_and_rejects_option_injection() {
        assert_eq!(
            parse_input("t=key&k=ctrl+c"),
            Ok(InputEvent::Key("ctrl+c".into()))
        );
        assert!(parse_input("t=key&k=--window").is_err());
        assert!(parse_input("t=key&k=a;b").is_err());
        assert!(parse_input("t=key&k=").is_err());
    }

    #[test]
    fn parses_chars() {
        assert_eq!(parse_input("t=char&c=97"), Ok(InputEvent::Char('a')));
        assert_eq!(parse_input("t=char&c=233"), Ok(InputEvent::Char('é')));
        assert!(parse_input("t=char&c=10").is_err()); // newline is a control char
        assert!(parse_input("t=char&c=55296").is_err()); // lone surrogate
        assert!(parse_input("t=scroll").is_err());
        assert!(parse_input("").is_err());
    }

    #[test]
    fn builds_xdotool_args() {
        let click = InputEvent::Click {
            x: 5,
            y: 6,
            button: 1,
        };
        assert_eq!(xdotool_args(&click), ["mousemove", "5", "6", "click", "1"]);
        assert_eq!(xdotool_args(&InputEvent::Char('-')), ["type", "--", "-"]);
        assert_eq!(
            xdotool_args(&InputEvent::Key("Return".into())),
            ["key", "--", "Return"]
        );
    }
}
