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
- `--input` (off by default) turns on mouse clicks and drags, the scroll wheel and keys from
  the page. They go to `xdotool` on X11, or to `ydotool` (1.x, needs `ydotoold` running with
  access to `/dev/uinput`) when `WAYLAND_DISPLAY` is set:
  - The page sends `POST /input?t=down&x=..&y=..&b=1..3` on mousedown, `t=move&x=..&y=..`
    while that button is held, and `t=up&...` on release. It sends one request at a time,
    so events arrive in order, and keeps at most one move queued.
    `t=click` (press and release in one request) also still works.
  - Other events: `t=scroll&x=..&y=..&n=<notches>`
    (-10..=10, non-zero, negative = up), `t=key&k=<keysym>` (e.g. `Return`, `ctrl+c`) or
    `t=char&c=<code point>`. The page sends named keys (arrows, Tab, F1–F12, …) as `t=key`
    with any held modifiers, shift included (`shift+Tab`). Shortcuts with ctrl/alt/super
    become `t=key` too, using the X keysym name for punctuation (`ctrl+slash`); a shortcut
    on a symbol with no name in that table, like `ctrl+?`, is not sent. Plain text and
    AltGr characters (`@` on a German layout) are sent as `t=char`.
    Coordinates are screen pixels, computed from the letterboxed
    `<img>`. The page banks wheel deltas into ~100 px notches, so a trackpad sends a few
    requests rather than one per tiny delta.
  - Press/release become `mousedown`/`mouseup` (xdotool) or `click 0x4?`/`0x8?` (ydotool).
  - Scrolling moves the pointer there first, then sends `click --repeat N 4|5` (xdotool) or
    `mousemove --wheel -y ±N` (ydotool, positive = up).
  - Requests must carry an `X-Tailremote` header. Other websites can't add a custom header
    cross-origin without a CORS preflight, which the server never approves, so they can't
    drive your desktop through your browser.
  - Responses: 204 when the input is injected, 400 for a malformed event (or one the
    Wayland backend can't produce), 403 when input is disabled or the header is missing,
    503 if `xdotool`/`ydotool` fails.
  - Keysyms are limited to `[A-Za-z0-9_+]`, so nothing reaches the tool as an option.
  - Wayland limits: `ydotool key` takes Linux key codes, not keysyms, so only the keys
    the page sends are mapped (modifiers, arrows, Return, Tab, F1–F12, etc., and
    letters/digits/punctuation on a US layout). Typed characters must be ASCII. ydotool emulates absolute pointer
    moves with relative ones, so pointer acceleration can put clicks off target.
- Other paths return 404. Other methods on the known paths return 405.
- Unit tests feed raw HTTP requests through the real request handler, in memory with no
  socket. They check the status codes above, that `/input` needs both `--input` and the
  header, and that a header sent after the 8 KiB head cap is not read. They also cover
  request-line and header parsing, routing, CLI flags, input-event
  parsing/validation (including scroll bounds and drag events) and the xdotool and ydotool
  argvs. One test also runs the xdotool commands for a click, a drag, scrolls and keys
  against a headless `Xvfb`. It checks that the pointer lands where requested, and that an
  `xev` window receives the expected button presses (1 for clicks, 5 for scrolling down, 4
  for up) and keysyms (`Control_L c`, `Return`, `minus`, `Control_L slash`, `F5`) in
  order. It skips locally if `Xvfb`, `xdotool` or `xev` is missing; CI installs all three.
  Another test runs the page's script under Node with a stub DOM. It fires mouse, wheel
  and key events (including shift+Tab, F5, ctrl+slash and AltGr), checks the exact requests
  sent, and checks that the server parses each one and has a ydotool mapping for each key.
  Nothing has been run against a real ydotool on Wayland (including wheel direction).

There is **no authentication** in the app. Anyone who can reach the bind address sees your
screen, and with `--input` controls it, so only use `--tailscale` (and your tailnet ACLs)
or localhost. Each frame is a full PNG, so expect a few frames per second at most.

## Scope

A single small binary that lets you see and later control your desktop from any browser
on your tailnet. No cloud relay, no accounts.

## Architecture

- `src/main.rs`, std only: `TcpListener` with one thread per connection. It reads the
  request head, capped at 8 KiB (`read_head`, `parse_request_line`), picks a `Route`
  (`route`) and writes a `Connection: close` response.
- `src/input.rs`: `parse_input` turns the query string into an `InputEvent`;
  `xdotool_args` / `ydotool_args` turn that into argvs. All three are pure.
  `Backend::detect` picks the tool from `WAYLAND_DISPLAY` and `Backend::run` runs it.
- Screenshots come from external tools through `std::process::Command`; the PNG bytes
  from stdout are the response body.
- `parse_bind` takes the Tailscale lookup as a closure so tests don't need Tailscale.

## Milestones

- **M1 — HTTP server + polled PNG frames + tailnet bind (done, built and tested in CI)**
- **M2 — input events: mouse/keyboard from the page through `xdotool` (X11) / `ydotool` (Wayland)
  (in progress: `POST /input` + `--input` + clicks, drag, keys and the scroll wheel via
  xdotool (X11) and ydotool (Wayland) done and unit-tested; in CI the xdotool path runs
  against Xvfb and an `xev` client checks which buttons and keys arrive; the `/input`
  403/400 gates are tested through the request handler; the page's own script runs under
  Node with a stub DOM, which checks the requests it sends and that the server accepts them;
  shift with named keys, F1–F12, punctuation shortcuts and AltGr characters are mapped
  for both backends; remaining: a
  hands-on check on a real X11 and Wayland desktop before marking it done)**
- M3 — WebSocket streaming with JPEG frames and dirty-region diffing
- M4 — auth from `tailscale whois` (allow-list tailnet users/devices)
- M5 — WebRTC video stream for low latency
