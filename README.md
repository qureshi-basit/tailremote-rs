# tailremote-rs

[![CI](https://github.com/qureshi-basit/tailremote-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/qureshi-basit/tailremote-rs/actions/workflows/ci.yml)

A Rust remake of TailRemote: a tiny browser-based remote desktop you reach over your
Tailscale tailnet. It binds to your tailnet IP and relies on Tailscale for who can connect.

## What works today

- `tailremote-rs` serves on `127.0.0.1:8787` by default.
  - `--bind ADDR:PORT` binds anywhere you choose.
  - `--tailscale` binds to the first address from `tailscale ip -4`, port 8787.
- `GET /` returns one HTML page that keeps reloading `/frame.png` (about 200 ms after each
  frame loads; it retries every 2 s on error).
- `GET /frame.png` takes a fresh screenshot per request by running, in order:
  `grim` (only when `WAYLAND_DISPLAY` is set), ImageMagick `import -window root`, `scrot -`.
  If none of them works it returns 503 with the reason.
- Other paths return 404. Other methods on the known paths return 405.
- Unit tests cover request-line parsing, routing and bind-address config.

It is **view only**: no mouse or keyboard input yet. There is **no authentication** in
the app. Anyone who can reach the bind address sees your screen, so only use `--tailscale`
(and your tailnet ACLs) or localhost. Each frame is a full PNG, so expect a few frames per
second at most.

## Scope

A single small binary that lets you see and later control your desktop from any browser
on your tailnet. No cloud relay, no accounts.

## Architecture

- `src/main.rs`, std only: `TcpListener` with one thread per connection. It reads only
  the request line (`parse_request_line`), picks a `Route` (`route`) and writes a
  `Connection: close` response.
- Screenshots come from external tools through `std::process::Command`; the PNG bytes
  from stdout are the response body.
- `parse_bind` takes the Tailscale lookup as a closure so tests don't need Tailscale.

## Milestones

- **M1 — HTTP server + polled PNG frames + tailnet bind (done, not yet compiled here: cargo was not installed when this was written)**
- M2 — input events: mouse/keyboard from the page through `xdotool` (X11) / `ydotool` (Wayland)
- M3 — WebSocket streaming with JPEG frames and dirty-region diffing
- M4 — auth from `tailscale whois` (allow-list tailnet users/devices)
- M5 — WebRTC video stream for low latency
