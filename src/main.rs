//! tailremote-rs: serve a page that polls /frame.png (a fresh screenshot per request)
//! and, with `--input`, forwards clicks, drags, wheel scrolls and keys to xdotool (X11) or
//! ydotool (Wayland).
//! std-only.

mod input;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;

const INDEX: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>tailremote</title>
<style>body{margin:0;background:#111}img{width:100vw;height:100vh;object-fit:contain}</style>
</head><body><img id="f" alt="remote screen">
<script>
const img = document.getElementById('f');
function next(){ img.src = '/frame.png?t=' + Date.now(); }
img.onload = () => setTimeout(next, 200);
img.onerror = () => setTimeout(next, 2000);
next();

// Input: the server answers 403 when started without --input; then we stop sending.
// Requests go one at a time: the server runs each on its own thread, so concurrent
// fetches could inject a mouseup before its mousedown, or typed letters out of order.
// `q` is a string, or a function read when its turn comes (so a queued move is current).
let live = true, queue = Promise.resolve();
function send(q){
  queue = queue.then(() => live && fetch('/input?' + (typeof q === 'function' ? q() : q),
      {method: 'POST', headers: {'X-Tailremote': '1'}})
    .then(r => { if (r.status === 403) live = false; })).catch(() => {});
}
// Screen pixel under the mouse event as `x=..&y=..`, or null outside the frame.
function at(e){
  if (!img.naturalWidth) return null;
  // object-fit: contain letterboxes the frame; undo that to get screen pixels.
  const r = img.getBoundingClientRect();
  const s = Math.min(r.width / img.naturalWidth, r.height / img.naturalHeight);
  const x = Math.floor((e.clientX - r.left - (r.width - img.naturalWidth * s) / 2) / s);
  const y = Math.floor((e.clientY - r.top - (r.height - img.naturalHeight * s) / 2) / s);
  if (x < 0 || y < 0 || x >= img.naturalWidth || y >= img.naturalHeight) return null;
  return `x=${x}&y=${y}`;
}
// Press and release are separate events so drags work. While a button is held, at most
// one move is queued; it sends the latest position, so moves never pile up behind a slow tool.
let held = 0, last = null, moveQueued = false;
img.addEventListener('mousedown', e => {
  const p = at(e);
  if (!p || held) return;
  held = e.button + 1;
  last = p;
  send(`t=down&${p}&b=${held}`);
  e.preventDefault();
});
document.addEventListener('mousemove', e => {
  const p = held && at(e);
  if (!p || p === last) return;
  last = p;
  if (moveQueued) return;
  moveQueued = true;
  send(() => { moveQueued = false; return `t=move&${last}`; });
});
// On document, so releasing outside the frame still ends the drag (at the last position).
document.addEventListener('mouseup', e => {
  if (e.button + 1 !== held) return;
  send(`t=up&${at(e) || last}&b=${held}`);
  held = 0;
});
// Wheel deltas come in pixels (deltaMode 0) or lines (1); bank them into ~100 px notches
// so a trackpad's many tiny deltas don't each spawn a process.
let wheel = 0;
img.addEventListener('wheel', e => {
  e.preventDefault();
  const p = at(e);
  if (!p) return;
  wheel += e.deltaMode ? e.deltaY * 40 : e.deltaY;
  const n = Math.max(-10, Math.min(10, Math.trunc(wheel / 100)));
  if (!n) return;
  wheel -= n * 100;
  send(`t=scroll&${p}&n=${n}`);
}, {passive: false});
img.addEventListener('contextmenu', e => e.preventDefault());
const KEYS = {Enter: 'Return', Backspace: 'BackSpace', Tab: 'Tab', Escape: 'Escape',
  Delete: 'Delete', ArrowLeft: 'Left', ArrowRight: 'Right', ArrowUp: 'Up', ArrowDown: 'Down',
  Home: 'Home', End: 'End', PageUp: 'Prior', PageDown: 'Next'};
for (let i = 1; i <= 12; i++) KEYS['F' + i] = 'F' + i;
// Keysym names for shortcuts like ctrl+/; the server only accepts [A-Za-z0-9_+].
const PUNCT = {' ': 'space', '-': 'minus', '=': 'equal', '[': 'bracketleft',
  ']': 'bracketright', ';': 'semicolon', "'": 'apostrophe', '`': 'grave', '\\': 'backslash',
  ',': 'comma', '.': 'period', '/': 'slash', '!': 'exclam', '@': 'at', '#': 'numbersign',
  '$': 'dollar', '%': 'percent', '^': 'asciicircum', '&': 'ampersand', '*': 'asterisk',
  '(': 'parenleft', ')': 'parenright', '_': 'underscore', '+': 'plus', '{': 'braceleft',
  '}': 'braceright', ':': 'colon', '"': 'quotedbl', '~': 'asciitilde', '|': 'bar',
  '<': 'less', '>': 'greater', '?': 'question'};
document.addEventListener('keydown', e => {
  const mods = (e.ctrlKey ? 'ctrl+' : '') + (e.altKey ? 'alt+' : '') + (e.metaKey ? 'super+' : '');
  // Shift only matters for named keys (shift+Tab); for characters it is already in e.key.
  if (KEYS[e.key]) send('t=key&k=' + mods + (e.shiftKey ? 'shift+' : '') + KEYS[e.key]);
  else if (mods && e.key.length === 1) send('t=key&k=' + mods + (PUNCT[e.key] || e.key));
  else if ([...e.key].length === 1) send('t=char&c=' + e.key.codePointAt(0));
  else return;
  e.preventDefault();
});
</script></body></html>"#;

/// Custom request header the page sends with input. Browsers will not attach a custom
/// header cross-origin without a CORS preflight (which we never approve), so other sites
/// cannot drive input through the user's browser.
const INPUT_HEADER: &str = "x-tailremote:";

/// Caps how much of a request we read, so a client cannot grow memory without bound.
const MAX_HEAD_BYTES: u64 = 8 * 1024;

#[derive(Debug, PartialEq)]
pub enum Route {
    Index,
    Frame,
    Input,
    NotFound,
    MethodNotAllowed,
}

/// Parses "GET /path?query HTTP/1.1" into (method, path, query); query is "" if absent.
pub fn parse_request_line(line: &str) -> Option<(&str, &str, &str)> {
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    parts.next().filter(|v| v.starts_with("HTTP/"))?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Some((method, path, query))
}

pub fn route(method: &str, path: &str) -> Route {
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => Route::Index,
        ("GET", "/frame.png") => Route::Frame,
        ("POST", "/input") => Route::Input,
        (_, "/") | (_, "/index.html") | (_, "/frame.png") | (_, "/input") => {
            Route::MethodNotAllowed
        }
        _ => Route::NotFound,
    }
}

/// Reads the request line and headers; returns the request line and whether the
/// input header was present.
pub fn read_head(mut r: impl BufRead) -> std::io::Result<(String, bool)> {
    let mut request_line = String::new();
    r.read_line(&mut request_line)?;
    let mut has_input_header = false;
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line.trim_end().is_empty() {
            break;
        }
        has_input_header |= line.to_ascii_lowercase().starts_with(INPUT_HEADER);
    }
    Ok((request_line, has_input_header))
}

#[derive(Debug, PartialEq)]
pub struct Config {
    pub addr: String,
    pub input: bool,
}

const USAGE: &str = "usage: tailremote-rs [--bind ADDR:PORT | --tailscale] [--input]";

/// Parses argv (without program name). `--bind ADDR` sets the address; `--tailscale` uses
/// `tailscale ip -4` with the default port; `--input` enables mouse/keyboard control.
pub fn parse_args(
    args: &[String],
    tailscale_ip: impl Fn() -> Option<String>,
) -> Result<Config, String> {
    let mut addr = None;
    let mut input = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let next_addr = match arg.as_str() {
            "--bind" => it.next().ok_or(USAGE)?.clone(),
            "--tailscale" => tailscale_ip()
                .map(|ip| format!("{ip}:8787"))
                .ok_or("could not get tailnet IP from `tailscale ip -4`")?,
            "--input" => {
                input = true;
                continue;
            }
            _ => return Err(USAGE.into()),
        };
        if addr.replace(next_addr).is_some() {
            return Err(USAGE.into());
        }
    }
    Ok(Config {
        addr: addr.unwrap_or_else(|| "127.0.0.1:8787".into()),
        input,
    })
}

fn tailscale_ip() -> Option<String> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    s.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

/// Tries grim (Wayland), then ImageMagick `import`, then scrot (X11); returns PNG bytes.
fn screenshot() -> Result<Vec<u8>, String> {
    let mut tools: Vec<(&str, Vec<&str>)> = vec![
        ("import", vec!["-window", "root", "png:-"]),
        ("scrot", vec!["-"]),
    ];
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        tools.insert(0, ("grim", vec!["-t", "png", "-"]));
    }
    for (tool, args) in tools {
        if let Ok(out) = Command::new(tool).args(&args).output() {
            if out.status.success() && !out.stdout.is_empty() {
                return Ok(out.stdout);
            }
        }
    }
    Err("no screenshot tool succeeded (tried grim/import/scrot)".into())
}

fn respond(stream: &mut impl Write, status: &str, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn text(stream: &mut impl Write, status: &str, body: &str) -> std::io::Result<()> {
    respond(stream, status, "text/plain", body.as_bytes())
}

/// Serves one request. Generic over the stream so tests can drive it without a socket.
fn handle(mut stream: impl Read + Write, input_enabled: bool) -> std::io::Result<()> {
    let (line, has_input_header) = read_head(BufReader::new((&mut stream).take(MAX_HEAD_BYTES)))?;
    let Some((method, path, query)) = parse_request_line(&line) else {
        return text(&mut stream, "400 Bad Request", "bad request");
    };
    let s = &mut stream;
    match route(method, path) {
        Route::Index => respond(s, "200 OK", "text/html; charset=utf-8", INDEX.as_bytes()),
        Route::Frame => match screenshot() {
            Ok(png) => respond(s, "200 OK", "image/png", &png),
            Err(e) => text(s, "503 Service Unavailable", &e),
        },
        Route::Input if !input_enabled => {
            text(s, "403 Forbidden", "input is disabled; start with --input")
        }
        Route::Input if !has_input_header => {
            text(s, "403 Forbidden", "missing X-Tailremote header")
        }
        Route::Input => {
            let backend = input::Backend::detect();
            match input::parse_input(query).and_then(|ev| backend.commands(&ev)) {
                Err(e) => text(s, "400 Bad Request", &e),
                Ok(cmds) => match backend.run(&cmds) {
                    Ok(()) => respond(s, "204 No Content", "text/plain", b""),
                    Err(e) => text(s, "503 Service Unavailable", &e),
                },
            }
        }
        Route::MethodNotAllowed => text(s, "405 Method Not Allowed", "method not allowed"),
        Route::NotFound => text(s, "404 Not Found", "not found"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = parse_args(&args, tailscale_ip).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let listener = TcpListener::bind(&cfg.addr).unwrap_or_else(|e| {
        eprintln!("bind {}: {e}", cfg.addr);
        std::process::exit(1);
    });
    let who = if cfg.input {
        "sees and controls"
    } else {
        "sees"
    };
    eprintln!(
        "tailremote-rs serving on http://{}/ (no auth: anyone who can reach this address {who} your screen)",
        cfg.addr
    );
    let input = cfg.input;
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle(stream, input);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_request_line() {
        assert_eq!(
            parse_request_line("GET /frame.png?t=123 HTTP/1.1\r\n"),
            Some(("GET", "/frame.png", "t=123"))
        );
        assert_eq!(parse_request_line("GET / HTTP/1.0"), Some(("GET", "/", "")));
        assert_eq!(parse_request_line("garbage"), None);
        assert_eq!(parse_request_line("GET / FTP"), None);
    }

    #[test]
    fn routes() {
        assert_eq!(route("GET", "/"), Route::Index);
        assert_eq!(route("GET", "/frame.png"), Route::Frame);
        assert_eq!(route("POST", "/input"), Route::Input);
        assert_eq!(route("GET", "/input"), Route::MethodNotAllowed);
        assert_eq!(route("POST", "/frame.png"), Route::MethodNotAllowed);
        assert_eq!(route("GET", "/etc/passwd"), Route::NotFound);
    }

    #[test]
    fn reads_head_and_detects_input_header() {
        let req = "POST /input?t=char&c=97 HTTP/1.1\r\nHost: x\r\nX-Tailremote: 1\r\n\r\nbody";
        let (line, marked) = read_head(req.as_bytes()).unwrap();
        assert_eq!(line, "POST /input?t=char&c=97 HTTP/1.1\r\n");
        assert!(marked);

        let plain = "POST /input HTTP/1.1\r\nHost: x\r\n\r\nX-Tailremote: 1\r\n";
        assert!(
            !read_head(plain.as_bytes()).unwrap().1,
            "body is not a header"
        );
    }

    /// Runs `handle` on a raw request held in memory and returns the raw response.
    fn serve(request: &str, input_enabled: bool) -> String {
        struct Conn {
            request: std::io::Cursor<Vec<u8>>,
            response: Vec<u8>,
        }
        impl Read for Conn {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.request.read(buf)
            }
        }
        impl Write for Conn {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.response.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut conn = Conn {
            request: std::io::Cursor::new(request.as_bytes().to_vec()),
            response: Vec::new(),
        };
        handle(&mut conn, input_enabled).unwrap();
        String::from_utf8(conn.response).unwrap()
    }

    fn status(response: &str) -> &str {
        response.lines().next().unwrap_or("")
    }

    // None of these requests reach a screenshot or input tool, so they are safe to run on a
    // developer's live desktop.
    #[test]
    fn handle_answers_with_the_right_status() {
        let page = serve("GET / HTTP/1.1\r\n\r\n", false);
        assert_eq!(status(&page), "HTTP/1.1 200 OK");
        assert!(
            page.contains("'X-Tailremote': '1'"),
            "page sends the input header"
        );

        let not_allowed = serve("GET /input HTTP/1.1\r\n\r\n", true);
        assert_eq!(status(&not_allowed), "HTTP/1.1 405 Method Not Allowed");
        let missing = serve("GET /nope HTTP/1.1\r\n\r\n", true);
        assert_eq!(status(&missing), "HTTP/1.1 404 Not Found");
        let garbage = serve("garbage\r\n\r\n", true);
        assert_eq!(status(&garbage), "HTTP/1.1 400 Bad Request");
    }

    #[test]
    fn input_needs_the_flag_and_the_header() {
        let click = "POST /input?t=click&x=1&y=1&b=1 HTTP/1.1\r\nX-Tailremote: 1\r\n\r\n";
        let off = serve(click, false);
        assert_eq!(status(&off), "HTTP/1.1 403 Forbidden");
        assert!(off.ends_with("start with --input"));

        let no_header = serve("POST /input?t=click&x=1&y=1&b=1 HTTP/1.1\r\n\r\n", true);
        assert_eq!(status(&no_header), "HTTP/1.1 403 Forbidden");
        assert!(no_header.ends_with("missing X-Tailremote header"));

        // Header names are case-insensitive; a bad event is rejected before any tool runs.
        let bad = serve(
            "POST /input?t=bogus HTTP/1.1\r\nx-tailremote: 1\r\n\r\n",
            true,
        );
        assert_eq!(status(&bad), "HTTP/1.1 400 Bad Request");
        assert!(bad.ends_with("unknown event type `bogus`"));
    }

    #[test]
    fn headers_past_the_size_cap_are_ignored() {
        let padding = format!("X-Pad: {}\r\n", "a".repeat(MAX_HEAD_BYTES as usize));
        let request = format!("POST /input?t=bogus HTTP/1.1\r\n{padding}X-Tailremote: 1\r\n\r\n");
        let response = serve(&request, true);
        assert_eq!(status(&response), "HTTP/1.1 403 Forbidden");
        assert!(response.ends_with("missing X-Tailremote header"));
    }

    /// Runs the page's own script under Node with a stub DOM, fires browser events at it and
    /// checks the `/input` requests it sends, then checks the server parses every one. This
    /// pins the page/server protocol and the letterbox maths without a browser. Skips when
    /// `node` is missing, except on CI (GitHub's Ubuntu runners ship it).
    #[test]
    fn page_script_sends_events_the_server_accepts() {
        use std::process::Stdio;

        let script = INDEX
            .split_once("<script>")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .expect("page has one script")
            .0;
        // A 1920x1080 frame shown in a 960x1000 box: scale 0.5, letterboxed 230 px top and
        // bottom, so client (480, 500) is screen (960, 540). Harness names avoid the page's.
        let stub = r#"
const listeners = {frame: {}, doc: {}}, sent = [];
const on = name => ({addEventListener: (t, f) => { listeners[name][t] = f; }});
const frame = Object.assign(on('frame'), {naturalWidth: 1920, naturalHeight: 1080,
  getBoundingClientRect: () => ({left: 0, top: 0, width: 960, height: 1000})});
globalThis.document = Object.assign(on('doc'), {getElementById: () => frame});
globalThis.setTimeout = () => {};
globalThis.fetch = (url, o) => {
  const u = new URL(url, 'http://localhost'); // as a browser does: trims spaces, drops #...
  sent.push(`${o.method} ${u.pathname}${u.search} ${o.headers['X-Tailremote']}`);
  return Promise.resolve({status: 204});
};
const fire = (target, type, e) =>
  listeners[target][type]({button: 0, preventDefault() {}, ...e});
"#;
        let events = r#"
fire('frame', 'mousedown', {clientX: 480, clientY: 500});
fire('doc', 'mousemove', {clientX: 490, clientY: 500});
fire('doc', 'mousemove', {clientX: 500, clientY: 510}); // coalesced with the one above
fire('doc', 'mouseup', {button: 2, clientX: 500, clientY: 510}); // not the held button
fire('doc', 'mouseup', {clientX: 500, clientY: 510});
fire('frame', 'mousedown', {clientX: 480, clientY: 100}); // in the letterbox bar
fire('frame', 'wheel', {clientX: 480, clientY: 500, deltaMode: 0, deltaY: 250});
fire('frame', 'wheel', {clientX: 480, clientY: 500, deltaMode: 1, deltaY: -3});
fire('frame', 'wheel', {clientX: 480, clientY: 500, deltaMode: 1, deltaY: -1});
fire('doc', 'keydown', {key: 'Enter'});
fire('doc', 'keydown', {key: 'c', ctrlKey: true});
fire('doc', 'keydown', {key: 'Tab', shiftKey: true});
fire('doc', 'keydown', {key: 'F5'});
fire('doc', 'keydown', {key: '/', ctrlKey: true});
fire('doc', 'keydown', {key: '?', shiftKey: true}); // shift is already in the character
fire('doc', 'keydown', {key: 'é'});
fire('doc', 'keydown', {key: 'Shift'});
fire('doc', 'keydown', {key: ' ', ctrlKey: true});
fire('doc', 'keydown', {key: '?', ctrlKey: true, shiftKey: true});
fire('doc', 'keydown', {key: '+', ctrlKey: true, shiftKey: true});
for (let c = 32; c < 127; c++) // every printable ASCII character as an alt shortcut
  fire('doc', 'keydown', {key: String.fromCharCode(c), altKey: true});
queue.then(() => console.log(sent.join('\n')));
"#;
        let child = Command::new("node")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            assert!(std::env::var_os("CI").is_none(), "node not installed on CI");
            return eprintln!("skipped: node not installed");
        };
        let program = format!("{stub}{script}{events}");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(program.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "node failed: {stderr}");

        let sent = String::from_utf8(out.stdout).unwrap();
        let queries: Vec<&str> = sent
            .lines()
            .map(|l| {
                l.strip_prefix("POST /input?")
                    .and_then(|l| l.strip_suffix(" 1"))
                    .unwrap_or_else(|| panic!("not a POST with the input header: {l}"))
            })
            .collect();
        let (alt_shortcuts, rest): (Vec<&str>, Vec<&str>) =
            queries.iter().partition(|q| q.starts_with("t=key&k=alt+"));
        assert_eq!(
            rest,
            [
                "t=down&x=960&y=540&b=1",
                "t=move&x=1000&y=560",
                "t=up&x=1000&y=560&b=1",
                "t=scroll&x=960&y=540&n=2",
                "t=scroll&x=960&y=540&n=-1",
                "t=key&k=Return",
                "t=key&k=ctrl+c",
                "t=key&k=shift+Tab",
                "t=key&k=F5",
                "t=key&k=ctrl+slash",
                "t=char&c=63",
                "t=char&c=233",
                "t=key&k=ctrl+space",
                "t=key&k=ctrl+question",
                "t=key&k=ctrl+plus",
            ]
        );
        // No two characters may collapse into the same Wayland key press.
        let presses: std::collections::HashSet<_> = alt_shortcuts
            .iter()
            .filter_map(|q| input::ydotool_args(&input::parse_input(q).ok()?).ok())
            .collect();
        assert_eq!(presses.len(), 95, "{alt_shortcuts:?}");
        for q in queries {
            let ev = input::parse_input(q).unwrap_or_else(|e| panic!("server rejects `{q}`: {e}"));
            // Every key the page sends must also exist in the Wayland (evdev) table.
            if matches!(ev, input::InputEvent::Key(_)) {
                assert!(
                    input::ydotool_args(&ev).is_ok(),
                    "no Wayland mapping for `{q}`"
                );
            }
        }
    }

    #[test]
    fn args_config() {
        fn s(v: &[&str]) -> Vec<String> {
            v.iter().map(|x| x.to_string()).collect()
        }
        let cfg = |addr: &str, input| Config {
            addr: addr.into(),
            input,
        };
        assert_eq!(parse_args(&[], || None), Ok(cfg("127.0.0.1:8787", false)));
        assert_eq!(
            parse_args(&s(&["--bind", "0.0.0.0:9000"]), || None),
            Ok(cfg("0.0.0.0:9000", false))
        );
        assert_eq!(
            parse_args(&s(&["--input", "--tailscale"]), || Some(
                "100.64.0.1".into()
            )),
            Ok(cfg("100.64.0.1:8787", true))
        );
        assert!(parse_args(&s(&["--tailscale"]), || None).is_err());
        assert!(parse_args(&s(&["--bind"]), || None).is_err());
        assert!(parse_args(&s(&["--bind", "a:1", "--bind", "b:2"]), || None).is_err());
        assert!(parse_args(&s(&["--nope"]), || None).is_err());
    }
}
