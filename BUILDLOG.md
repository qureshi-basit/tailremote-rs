# Build log

## 2026-12-18 — M2: click and key input over POST /input (X11, opt-in)

**What changed**
- New `src/input.rs`: `parse_input` turns `t=click|key|char` query strings into an
  `InputEvent`; `xdotool_args` builds the argv; `inject` runs `xdotool`. Keysyms are
  limited to `[A-Za-z0-9_+]` and chars must be printable.
- `POST /input` route, gated twice: the new `--input` flag (off by default) and an
  `X-Tailremote` request header. The server now reads all request headers, capped at 8 KiB.
- CLI parsing became `parse_args -> Config { addr, input }`. It rejects two bind targets
  instead of silently picking one.
- The page sends mousedown (with coordinates mapped back through `object-fit: contain`
  letterboxing) and keydown events. It stops after the first 403.

**Why this step**
Input is the core of M2. Once the endpoint, the validation and the safety gates exist,
Wayland (`ydotool`), drag and scroll are just more `InputEvent` variants and another
argv builder. No new crates: the query parsing is a few lines of `split('&')`.

**Gotcha worth sharing**
A localhost-only server with no auth is still reachable from every website you visit:
a cross-site `<form method=POST>` or `fetch(..., {mode: 'no-cors'})` to
`http://127.0.0.1:8787/input` is a "simple request", so the browser sends it without
asking. It can't read the response, but it doesn't need to; the click already happened.
The cheapest fix is to require a custom header. Browsers won't add one cross-origin
without a CORS preflight, and a server that never answers preflights never approves one.
Escaping arguments doesn't help here, because no shell is involved. The real injection risk was `xdotool key --window`:
a keysym starting with `-` is parsed as an option. Hence the allow-list, and `--` before
user values.

**Next step**
Wayland support: pick `ydotool` when `WAYLAND_DISPLAY` is set (mirroring the grim/import
choice for screenshots) and map `InputEvent` to its argv. Then add pointer move/drag and
the scroll wheel.
