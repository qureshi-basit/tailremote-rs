//! M2 input: browser events arrive as the query string of `POST /input` and become
//! `xdotool` (X11) or `ydotool` (Wayland) commands. Parsing and argv building are pure, so
//! they are tested without a display server.

use std::process::Command;

/// What a button event does: a full click, or one half of a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Click,
    Down,
    Up,
}

#[derive(Debug, PartialEq)]
pub enum InputEvent {
    /// Move the pointer to screen pixel (x, y), then click, press or release X button 1..=3.
    Button {
        x: u32,
        y: u32,
        button: u8,
        press: Press,
    },
    /// Move the pointer to (x, y); the page sends it while a button is held, i.e. a drag.
    Move { x: u32, y: u32 },
    /// An X keysym, optionally with modifiers: `Return`, `ctrl+c`, `alt+Left`.
    Key(String),
    /// One printable character to type.
    Char(char),
    /// Move the pointer to (x, y), then turn the wheel `steps` notches (positive = down).
    Scroll { x: u32, y: u32, steps: i8 },
}

/// Most wheel notches in one event; bounds how long one request can keep the tool busy.
pub const MAX_SCROLL_STEPS: i8 = 10;

/// Parses `t=click&x=10&y=20&b=1` (or `t=down` / `t=up`), `t=move&x=10&y=20`, `t=key&k=ctrl+c`, `t=char&c=97` (decimal code point)
/// or `t=scroll&x=10&y=20&n=-3` (wheel notches, negative = up).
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
    let button = |press| {
        let button = num("b")?;
        if !(1..=3).contains(&button) {
            return Err("`b` must be 1, 2 or 3".to_string());
        }
        Ok(InputEvent::Button {
            x: num("x")?,
            y: num("y")?,
            button: button as u8,
            press,
        })
    };
    match get("t")? {
        "click" => button(Press::Click),
        "down" => button(Press::Down),
        "up" => button(Press::Up),
        "move" => Ok(InputEvent::Move {
            x: num("x")?,
            y: num("y")?,
        }),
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
        "scroll" => {
            let steps = get("n")?
                .parse::<i8>()
                .ok()
                .filter(|n| *n != 0 && n.unsigned_abs() <= MAX_SCROLL_STEPS.unsigned_abs())
                .ok_or(format!(
                    "`n` must be a non-zero step count within ±{MAX_SCROLL_STEPS}"
                ))?;
            Ok(InputEvent::Scroll {
                x: num("x")?,
                y: num("y")?,
                steps,
            })
        }
        other => Err(format!("unknown event type `{other}`")),
    }
}

/// The xdotool argv for one event.
pub fn xdotool_args(ev: &InputEvent) -> Vec<String> {
    match ev {
        InputEvent::Button {
            x,
            y,
            button,
            press,
        } => vec![
            "mousemove".into(),
            x.to_string(),
            y.to_string(),
            match press {
                Press::Click => "click",
                Press::Down => "mousedown",
                Press::Up => "mouseup",
            }
            .into(),
            button.to_string(),
        ],
        InputEvent::Move { x, y } => vec!["mousemove".into(), x.to_string(), y.to_string()],
        InputEvent::Key(k) => vec!["key".into(), "--".into(), xdotool_combo(k)],
        InputEvent::Char(c) => vec!["type".into(), "--".into(), c.to_string()],
        // X has no wheel axis: buttons 4 and 5 are one notch up and down.
        InputEvent::Scroll { x, y, steps } => vec![
            "mousemove".into(),
            x.to_string(),
            y.to_string(),
            "click".into(),
            "--repeat".into(),
            steps.unsigned_abs().to_string(),
            if *steps < 0 { "4" } else { "5" }.into(),
        ],
    }
}

/// F1..F12 go to xdotool as X keycodes (evdev code + 8). By keysym, xdotool 3.20160805 holds
/// Alt down with them under xkb-data 2.46 (Ubuntu 26.04), whose F-key type maps Alt to level 1.
fn xdotool_combo(k: &str) -> String {
    k.split('+')
        .map(|part| match part.strip_prefix('F').map(str::parse::<u8>) {
            Some(Ok(1..=12)) => (evdev_code(part).unwrap() + 8).to_string(),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Linux evdev key codes (`linux/input-event-codes.h`) for the keysyms the page sends.
/// ydotool 1.x `key` takes these codes, not keysyms. Letters assume a US QWERTY layout.
fn evdev_code(name: &str) -> Option<u16> {
    let code = match name {
        "ctrl" | "control" => 29,
        "shift" => 42,
        "alt" => 56,
        "super" | "meta" => 125,
        "Escape" => 1,
        "BackSpace" => 14,
        "Tab" => 15,
        "Return" => 28,
        "space" => 57,
        "Home" => 102,
        "Up" => 103,
        "Prior" => 104,
        "Left" => 105,
        "Right" => 106,
        "End" => 107,
        "Down" => 108,
        "Next" => 109,
        "Delete" => 111,
        "minus" => 12,
        "equal" => 13,
        "bracketleft" => 26,
        "bracketright" => 27,
        "semicolon" => 39,
        "apostrophe" => 40,
        "grave" => 41,
        "backslash" => 43,
        "comma" => 51,
        "period" => 52,
        "slash" => 53,
        // F1..F10 are 59..68; F11 and F12 were added later as 87 and 88.
        "F11" => 87,
        "F12" => 88,
        f if f.starts_with('F') => match f[1..].parse::<u16>() {
            Ok(n @ 1..=10) => 58 + n,
            _ => return None,
        },
        _ => {
            let mut chars = name.chars();
            let c = chars.next().filter(|_| chars.next().is_none())?;
            let rows = [
                ("1234567890", 2),
                ("qwertyuiop", 16),
                ("asdfghjkl", 30),
                ("zxcvbnm", 44),
            ];
            return rows
                .iter()
                .find_map(|(row, base)| row.find(c).map(|i| base + i as u16));
        }
    };
    Some(code)
}

/// The unshifted keysym on the same US key, for keysyms that need shift: `C` -> `c`,
/// `question` -> `slash`. xdotool works this out from the X keymap; evdev codes can't.
fn unshifted(name: &str) -> Option<String> {
    let base = match name {
        "exclam" => "1",
        "at" => "2",
        "numbersign" => "3",
        "dollar" => "4",
        "percent" => "5",
        "asciicircum" => "6",
        "ampersand" => "7",
        "asterisk" => "8",
        "parenleft" => "9",
        "parenright" => "0",
        "underscore" => "minus",
        "plus" => "equal",
        "braceleft" => "bracketleft",
        "braceright" => "bracketright",
        "colon" => "semicolon",
        "quotedbl" => "apostrophe",
        "asciitilde" => "grave",
        "bar" => "backslash",
        "less" => "comma",
        "greater" => "period",
        "question" => "slash",
        _ if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() => {
            return Some(name.to_ascii_lowercase());
        }
        _ => return None,
    };
    Some(base.to_string())
}

/// The ydotool 1.x invocations for one event. Errors for keys or characters ydotool
/// cannot produce (non-ASCII text, keysyms outside the table above).
pub fn ydotool_args(ev: &InputEvent) -> Result<Vec<Vec<String>>, String> {
    let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let move_to = |x: &u32, y: &u32| {
        argv(&[
            "mousemove",
            "--absolute",
            "-x",
            &x.to_string(),
            "-y",
            &y.to_string(),
        ])
    };
    match ev {
        InputEvent::Button {
            x,
            y,
            button,
            press,
        } => {
            // ydotool numbers buttons left=0, right=1, middle=2 (X uses 1, 3, 2); the high
            // bits pick the action: 0x40 press, 0x80 release, 0xC0 both.
            let flags = match press {
                Press::Click => 0xC0,
                Press::Down => 0x40,
                Press::Up => 0x80,
            };
            let code = flags | [0, 2, 1][usize::from(*button - 1)];
            Ok(vec![
                move_to(x, y),
                argv(&["click", &format!("{code:#04X}")]),
            ])
        }
        InputEvent::Move { x, y } => Ok(vec![move_to(x, y)]),
        InputEvent::Key(k) => {
            let mut codes = Vec::new();
            for part in k.split('+') {
                let base = unshifted(part);
                if base.is_some() {
                    codes.push(42);
                }
                let code = evdev_code(base.as_deref().unwrap_or(part));
                codes.push(code.ok_or(format!("no Wayland key for `{part}`"))?);
            }
            let mut args = vec!["key".to_string()];
            args.extend(codes.iter().map(|c| format!("{c}:1")));
            args.extend(codes.iter().rev().map(|c| format!("{c}:0")));
            Ok(vec![args])
        }
        InputEvent::Char(c) if c.is_ascii() => Ok(vec![argv(&["type", "--", &c.to_string()])]),
        InputEvent::Char(c) => Err(format!("ydotool cannot type `{c}` (ASCII only)")),
        // `--wheel` sends REL_WHEEL with the -y value, where positive means up: flip the sign.
        InputEvent::Scroll { x, y, steps } => Ok(vec![
            move_to(x, y),
            argv(&[
                "mousemove",
                "--wheel",
                "-x",
                "0",
                "-y",
                &(-steps).to_string(),
            ]),
        ]),
    }
}

/// Which injector to use; mirrors the screenshot choice (grim when on Wayland).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backend {
    Xdotool,
    Ydotool,
}

impl Backend {
    pub fn detect() -> Self {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            Backend::Ydotool
        } else {
            Backend::Xdotool
        }
    }

    fn program(self) -> &'static str {
        match self {
            Backend::Xdotool => "xdotool",
            Backend::Ydotool => "ydotool",
        }
    }

    /// The invocations (argv without program name) that inject `ev`, run in order.
    pub fn commands(self, ev: &InputEvent) -> Result<Vec<Vec<String>>, String> {
        match self {
            Backend::Xdotool => Ok(vec![xdotool_args(ev)]),
            Backend::Ydotool => ydotool_args(ev),
        }
    }

    /// Runs the commands from `commands`, stopping at the first failure.
    pub fn run(self, commands: &[Vec<String>]) -> Result<(), String> {
        let tool = self.program();
        for args in commands {
            let out = Command::new(tool)
                .args(args)
                .output()
                .map_err(|e| format!("{tool}: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "{tool} failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_click() {
        assert_eq!(
            parse_input("t=click&x=10&y=20&b=3"),
            Ok(InputEvent::Button {
                x: 10,
                y: 20,
                button: 3,
                press: Press::Click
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
        assert!(parse_input("t=wiggle").is_err());
        assert!(parse_input("").is_err());
    }

    #[test]
    fn parses_scroll_within_bounds() {
        assert_eq!(
            parse_input("t=scroll&x=1&y=2&n=-3"),
            Ok(InputEvent::Scroll {
                x: 1,
                y: 2,
                steps: -3
            })
        );
        assert!(parse_input("t=scroll&x=1&y=2&n=10").is_ok());
        for bad in ["0", "11", "-11", "-128", "300", "1.5", ""] {
            assert!(
                parse_input(&format!("t=scroll&x=1&y=2&n={bad}")).is_err(),
                "{bad}"
            );
        }
        assert!(parse_input("t=scroll&x=1&n=1").is_err());
    }

    #[test]
    fn parses_drag_events() {
        assert_eq!(
            parse_input("t=down&x=1&y=2&b=1"),
            Ok(InputEvent::Button {
                x: 1,
                y: 2,
                button: 1,
                press: Press::Down
            })
        );
        assert!(matches!(
            parse_input("t=up&x=1&y=2&b=3"),
            Ok(InputEvent::Button {
                press: Press::Up,
                ..
            })
        ));
        assert!(parse_input("t=up&x=1&y=2&b=0").is_err());
        assert!(parse_input("t=down&x=1&y=2").is_err());
        assert_eq!(
            parse_input("t=move&x=7&y=8"),
            Ok(InputEvent::Move { x: 7, y: 8 })
        );
        assert!(parse_input("t=move&x=7").is_err());
    }

    #[test]
    fn builds_drag_argvs() {
        let button = |button, press| InputEvent::Button {
            x: 5,
            y: 6,
            button,
            press,
        };
        assert_eq!(
            xdotool_args(&button(1, Press::Down)),
            ["mousemove", "5", "6", "mousedown", "1"]
        );
        assert_eq!(
            xdotool_args(&button(3, Press::Up)),
            ["mousemove", "5", "6", "mouseup", "3"]
        );
        assert_eq!(
            xdotool_args(&InputEvent::Move { x: 5, y: 6 }),
            ["mousemove", "5", "6"]
        );
        // ydotool: 0x40 = press only, 0x80 = release only; low bits are kernel button order.
        assert_eq!(
            ydotool_args(&button(1, Press::Down)).unwrap()[1],
            ["click", "0x40"]
        );
        assert_eq!(
            ydotool_args(&button(3, Press::Up)).unwrap()[1],
            ["click", "0x81"]
        );
        assert_eq!(
            ydotool_args(&InputEvent::Move { x: 5, y: 6 }).unwrap(),
            [["mousemove", "--absolute", "-x", "5", "-y", "6"]]
        );
    }

    #[test]
    fn builds_scroll_argvs() {
        let scroll = |steps| InputEvent::Scroll { x: 5, y: 6, steps };
        assert_eq!(
            xdotool_args(&scroll(-3)),
            ["mousemove", "5", "6", "click", "--repeat", "3", "4"]
        );
        assert_eq!(xdotool_args(&scroll(2))[5..], ["2", "5"]);
        assert_eq!(
            ydotool_args(&scroll(2)).unwrap(),
            [
                vec!["mousemove", "--absolute", "-x", "5", "-y", "6"],
                vec!["mousemove", "--wheel", "-x", "0", "-y", "-2"]
            ]
        );
        assert_eq!(ydotool_args(&scroll(-1)).unwrap()[1][5], "1");
    }

    #[test]
    fn builds_xdotool_args() {
        let click = InputEvent::Button {
            x: 5,
            y: 6,
            button: 1,
            press: Press::Click,
        };
        assert_eq!(xdotool_args(&click), ["mousemove", "5", "6", "click", "1"]);
        assert_eq!(xdotool_args(&InputEvent::Char('-')), ["type", "--", "-"]);
        assert_eq!(
            xdotool_args(&InputEvent::Key("Return".into())),
            ["key", "--", "Return"]
        );
        let key = |k: &str| xdotool_args(&InputEvent::Key(k.into()));
        assert_eq!(key("F5"), ["key", "--", "71"]);
        assert_eq!(key("ctrl+F12"), ["key", "--", "ctrl+96"]);
        assert_eq!(key("F"), ["key", "--", "F"]);
        assert_eq!(key("F13"), ["key", "--", "F13"]);
    }

    #[test]
    fn ydotool_click_reorders_buttons() {
        let click = |button| {
            ydotool_args(&InputEvent::Button {
                x: 5,
                y: 6,
                button,
                press: Press::Click,
            })
            .unwrap()
        };
        assert_eq!(
            click(1),
            [
                vec!["mousemove", "--absolute", "-x", "5", "-y", "6"],
                vec!["click", "0xC0"]
            ]
        );
        // X button 2 is middle (ydotool 2), X button 3 is right (ydotool 1).
        assert_eq!(click(2)[1], ["click", "0xC2"]);
        assert_eq!(click(3)[1], ["click", "0xC1"]);
    }

    #[test]
    fn ydotool_keys_are_evdev_codes_pressed_then_released_in_reverse() {
        let key = |k: &str| ydotool_args(&InputEvent::Key(k.into()));
        let ok = |k: &str| key(k).unwrap().remove(0);
        assert_eq!(ok("Return"), ["key", "28:1", "28:0"]);
        assert_eq!(ok("ctrl+c"), ["key", "29:1", "46:1", "46:0", "29:0"]);
        assert_eq!(
            ok("ctrl+alt+Left"),
            ["key", "29:1", "56:1", "105:1", "105:0", "56:0", "29:0"]
        );
        // An uppercase letter adds shift, matching what xdotool does with `ctrl+C`.
        assert_eq!(
            ok("ctrl+C"),
            ["key", "29:1", "42:1", "46:1", "46:0", "42:0", "29:0"]
        );
        assert_eq!(ok("super+1"), ["key", "125:1", "2:1", "2:0", "125:0"]);
        assert_eq!(ok("alt+m"), ["key", "56:1", "50:1", "50:0", "56:0"]);
        assert_eq!(ok("shift+Tab"), ["key", "42:1", "15:1", "15:0", "42:0"]);
        assert_eq!(ok("F1"), ["key", "59:1", "59:0"]);
        assert_eq!(ok("F10"), ["key", "68:1", "68:0"]);
        assert_eq!(ok("F12"), ["key", "88:1", "88:0"]);
        assert_eq!(ok("ctrl+slash"), ["key", "29:1", "53:1", "53:0", "29:0"]);
        assert_eq!(ok("ctrl+minus"), ["key", "29:1", "12:1", "12:0", "29:0"]);
        // Shifted punctuation is shift plus the US key that carries it.
        assert_eq!(
            ok("ctrl+question"),
            ["key", "29:1", "42:1", "53:1", "53:0", "42:0", "29:0"]
        );
        assert_eq!(ok("plus"), ["key", "42:1", "13:1", "13:0", "42:0"]);
        assert_eq!(ok("at"), ["key", "42:1", "3:1", "3:0", "42:0"]);
        assert!(key("F13").is_err());
        assert!(key("F0").is_err());
        // A lone `F` is still the letter (shift+f), not a function key.
        assert_eq!(ok("F"), ["key", "42:1", "33:1", "33:0", "42:0"]);
        assert!(key("ctrl+Ctrl").is_err());
    }

    #[test]
    fn ydotool_types_ascii_only() {
        assert_eq!(
            ydotool_args(&InputEvent::Char('-')).unwrap(),
            [["type", "--", "-"]]
        );
        assert!(ydotool_args(&InputEvent::Char('é')).is_err());
    }

    /// Kills the X server even when an assertion fails mid-test.
    struct KillOnDrop(std::process::Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The button numbers and keysym names of the ButtonPress/KeyPress events in `xev`
    /// output, in order. Each event is a header line followed by indented detail lines:
    /// `    state 0x0, button 5, same_screen YES` or
    /// `    state 0x4, keycode 54 (keysym 0x63, c), same_screen YES,`.
    fn xev_presses(log: &str) -> Vec<String> {
        let mut presses = Vec::new();
        let mut in_press = false;
        for line in log.lines() {
            if !line.starts_with(' ') {
                in_press =
                    line.starts_with("ButtonPress event") || line.starts_with("KeyPress event");
            } else if in_press {
                if let Some((_, rest)) = line.split_once(", button ") {
                    presses.push(format!("button {}", rest.split(',').next().unwrap()));
                } else if let Some((_, rest)) = line.split_once("(keysym ") {
                    let name = rest.split_once(", ").and_then(|(_, n)| n.split_once(')'));
                    presses.push(name.unwrap().0.to_string());
                }
            }
        }
        presses
    }

    #[test]
    fn reads_xev_presses() {
        let log = "Outer window is 0x200001, inner window is 0x200002\n\n\
            ButtonPress event, serial 18, synthetic NO, window 0x200001,\n    \
            root 0x1d8, subw 0x0, time 1, (100,50), root:(100,50),\n    \
            state 0x0, button 5, same_screen YES\n\n\
            ButtonRelease event, serial 18, synthetic NO, window 0x200001,\n    \
            state 0x1000, button 5, same_screen YES\n\n\
            KeyPress event, serial 18, synthetic NO, window 0x200001,\n    \
            root 0x1d8, subw 0x0, time 2, (100,50), root:(100,50),\n    \
            state 0x4, keycode 54 (keysym 0x63, c), same_screen YES,\n    \
            XLookupString gives 1 bytes: (03) \"\x03\"\n";
        assert_eq!(xev_presses(log), ["button 5", "c"]);
    }

    /// End to end on X11: query string -> `parse_input` -> `Backend::commands` -> the real
    /// `xdotool`, against a headless `Xvfb`, with `xev` standing in for an application. Skips
    /// when a tool is missing, except on CI, which installs them so this can't pass silently.
    #[test]
    fn xdotool_argvs_drive_a_real_x_server() {
        use std::io::{BufRead, BufReader, Read};
        use std::process::Stdio;

        let skip = |why: &str| {
            assert!(std::env::var_os("CI").is_none(), "{why} on CI");
            eprintln!("skipped: {why}");
        };
        if Command::new("xdotool").arg("version").output().is_err() {
            return skip("xdotool not installed");
        }
        if Command::new("xev").arg("-version").output().is_err() {
            return skip("xev not installed");
        }
        // `-displayfd 1` makes Xvfb pick a free display and print its number on stdout.
        // `-noreset`: by default X resets when its last client leaves, and each xdotool
        // run is the only client, so every move would snap back to the screen centre.
        let spawned = Command::new("Xvfb")
            .args([
                "-noreset",
                "-displayfd",
                "1",
                "-screen",
                "0",
                "640x480x24",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut xvfb) = spawned.map(KillOnDrop) else {
            return skip("Xvfb not installed");
        };
        let mut number = String::new();
        BufReader::new(xvfb.0.stdout.take().unwrap())
            .read_line(&mut number)
            .unwrap();
        assert!(!number.trim().is_empty(), "Xvfb did not start");
        let display = format!(":{}", number.trim());

        let xdotool = |args: &[String]| {
            let out = Command::new("xdotool")
                .args(args)
                .env("DISPLAY", &display)
                .output()
                .unwrap();
            assert!(out.status.success(), "xdotool {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let inject = |query: &str| {
            let ev = parse_input(query).unwrap();
            for args in Backend::Xdotool.commands(&ev).unwrap() {
                xdotool(&args);
            }
        };
        let pointer = || xdotool(&["getmouselocation".into(), "--shell".into()]);

        // The "application": a 300x300 window at the origin, covering every point used below.
        // With no window manager, X's default focus is PointerRoot, so keys go to it too.
        let mut xev = Command::new("xev")
            .args([
                "-geometry",
                "300x300+0+0",
                "-event",
                "button",
                "-event",
                "keyboard",
            ])
            .env("DISPLAY", &display)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let search = [
            "search",
            "--sync",
            "--onlyvisible",
            "--name",
            "^Event Tester$",
        ];
        xdotool(&search.map(String::from));

        inject("t=click&x=100&y=50&b=1");
        assert!(pointer().starts_with("X=100\nY=50\n"), "{}", pointer());

        // A drag ends where the release happened.
        inject("t=down&x=10&y=20&b=1");
        inject("t=move&x=30&y=40");
        inject("t=up&x=31&y=41&b=1");
        assert!(pointer().starts_with("X=31\nY=41\n"), "{}", pointer());

        inject("t=scroll&x=200&y=120&n=3");
        inject("t=scroll&x=200&y=120&n=-2");
        assert!(pointer().starts_with("X=200\nY=120\n"), "{}", pointer());

        // Keys and characters that look like options must reach xdotool as values.
        inject("t=key&k=ctrl+c");
        inject("t=key&k=Return");
        inject("t=char&c=45"); // '-'
        inject("t=key&k=ctrl+slash");
        inject("t=key&k=F5");
        inject("t=key&k=ctrl+space");
        inject("t=key&k=ctrl+question");

        // xev's stdout is a pipe, so C stdio may block-buffer it. Stopping the server makes
        // xev exit on an X I/O error through `exit()`, which flushes; killing xev might not.
        xvfb.0.kill().unwrap();
        let mut log = String::new();
        xev.stdout.take().unwrap().read_to_string(&mut log).unwrap();
        xev.wait().unwrap();
        assert_eq!(
            xev_presses(&log),
            [
                "button 1", // click
                "button 1", // drag press (its release is not a press)
                "button 5", // n=3: three notches down
                "button 5",
                "button 5",
                "button 4", // n=-2: two notches up
                "button 4",
                "Control_L", // ctrl+c
                "c",
                "Return",
                "minus",
                "Control_L", // ctrl+slash
                "slash",
                "F5",
                "Control_L", // ctrl+space
                "space",
                "Control_L", // ctrl+question: xdotool adds the shift
                "Shift_L",
                "question",
            ],
            "{log}"
        );
    }

    #[test]
    fn backend_commands_wrap_the_argv_builders() {
        let ev = InputEvent::Key("Tab".into());
        assert_eq!(Backend::Xdotool.commands(&ev), Ok(vec![xdotool_args(&ev)]));
        assert_eq!(Backend::Ydotool.commands(&ev), ydotool_args(&ev));
    }
}
