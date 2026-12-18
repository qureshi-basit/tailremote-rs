//! tailremote-rs M1: serve a page that polls /frame.png, a fresh screenshot per request. std-only.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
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
</script></body></html>"#;

#[derive(Debug, PartialEq)]
pub enum Route {
    Index,
    Frame,
    NotFound,
    MethodNotAllowed,
}

/// Parses "GET /path?query HTTP/1.1" into (method, path without query).
pub fn parse_request_line(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    parts.next().filter(|v| v.starts_with("HTTP/"))?;
    Some((method, target.split('?').next().unwrap_or(target)))
}

pub fn route(method: &str, path: &str) -> Route {
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => Route::Index,
        ("GET", "/frame.png") => Route::Frame,
        (_, "/") | (_, "/index.html") | (_, "/frame.png") => Route::MethodNotAllowed,
        _ => Route::NotFound,
    }
}

/// Returns the bind address from argv (without program name).
/// `--bind ADDR` sets it; `--tailscale` uses `tailscale ip -4` with the default port.
pub fn parse_bind(args: &[String], tailscale_ip: impl Fn() -> Option<String>) -> Result<String, String> {
    match args {
        [] => Ok("127.0.0.1:8787".into()),
        [flag, addr] if flag.as_str() == "--bind" => Ok(addr.clone()),
        [flag] if flag.as_str() == "--tailscale" => tailscale_ip()
            .map(|ip| format!("{ip}:8787"))
            .ok_or_else(|| "could not get tailnet IP from `tailscale ip -4`".into()),
        _ => Err("usage: tailremote-rs [--bind ADDR:PORT | --tailscale]".into()),
    }
}

fn tailscale_ip() -> Option<String> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    s.lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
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

fn respond(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn handle(mut stream: TcpStream) -> std::io::Result<()> {
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let r = match parse_request_line(&line) {
        Some((m, p)) => route(m, p),
        None => return respond(&mut stream, "400 Bad Request", "text/plain", b"bad request"),
    };
    match r {
        Route::Index => respond(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX.as_bytes()),
        Route::Frame => match screenshot() {
            Ok(png) => respond(&mut stream, "200 OK", "image/png", &png),
            Err(e) => respond(&mut stream, "503 Service Unavailable", "text/plain", e.as_bytes()),
        },
        Route::MethodNotAllowed => respond(&mut stream, "405 Method Not Allowed", "text/plain", b"method not allowed"),
        Route::NotFound => respond(&mut stream, "404 Not Found", "text/plain", b"not found"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let addr = parse_bind(&args, tailscale_ip).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let listener = TcpListener::bind(&addr).unwrap_or_else(|e| {
        eprintln!("bind {addr}: {e}");
        std::process::exit(1);
    });
    eprintln!("tailremote-rs serving on http://{addr}/ (no auth: anyone who can reach this address sees your screen)");
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle(stream);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_request_line() {
        assert_eq!(parse_request_line("GET /frame.png?t=123 HTTP/1.1\r\n"), Some(("GET", "/frame.png")));
        assert_eq!(parse_request_line("GET / HTTP/1.0"), Some(("GET", "/")));
        assert_eq!(parse_request_line("garbage"), None);
        assert_eq!(parse_request_line("GET / FTP"), None);
    }

    #[test]
    fn routes() {
        assert_eq!(route("GET", "/"), Route::Index);
        assert_eq!(route("GET", "/frame.png"), Route::Frame);
        assert_eq!(route("POST", "/frame.png"), Route::MethodNotAllowed);
        assert_eq!(route("GET", "/etc/passwd"), Route::NotFound);
    }

    #[test]
    fn bind_config() {
        fn s(v: &[&str]) -> Vec<String> {
            v.iter().map(|x| x.to_string()).collect()
        }
        assert_eq!(parse_bind(&[], || None).unwrap(), "127.0.0.1:8787");
        assert_eq!(parse_bind(&s(&["--bind", "0.0.0.0:9000"]), || None).unwrap(), "0.0.0.0:9000");
        assert_eq!(parse_bind(&s(&["--tailscale"]), || Some("100.64.0.1".into())).unwrap(), "100.64.0.1:8787");
        assert!(parse_bind(&s(&["--tailscale"]), || None).is_err());
        assert!(parse_bind(&s(&["--nope"]), || None).is_err());
    }
}
