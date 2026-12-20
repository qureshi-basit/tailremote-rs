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

## 2026-12-18 — M2: Wayland input via ydotool

**What changed**
- New `ydotool_args`: clicks become `mousemove --absolute -x X -y Y` then `click 0xC?`;
  keys become Linux evdev codes pressed in order and released in reverse
  (`ctrl+c` → `key 29:1 46:1 46:0 29:0`); characters become `type -- c` (ASCII only).
- New `Backend { Xdotool, Ydotool }`: `detect` picks from `WAYLAND_DISPLAY`, `commands`
  builds one or more argvs, `run` executes them in order. It replaces `inject`.
- An event the backend can't produce (say `é` or an unmapped key on Wayland) is now a 400
  before anything runs, not a 503 from a failed tool.
- Four new unit tests for the ydotool argvs; still no new crates.

**Why this step**
Under Wayland, xdotool only reaches XWayland windows, so the server was effectively
view-only on most current desktops. With both backends behind one `commands` function,
drag and scroll are now a new `InputEvent` variant plus one match arm per backend.

**Gotcha worth sharing**
xdotool and ydotool look interchangeable but aren't. `xdotool key ctrl+c` takes X keysym
names. `ydotool key` (1.x) takes raw kernel key codes with an explicit press/release state,
`29:1 46:1 46:0 29:0`, so you need your own keysym→evdev table, and letters only line up
on a US layout. Mouse buttons are numbered differently too: in X, button 2 is middle and
3 is right. ydotool uses kernel order, left=0, right=1, middle=2. A naive `button - 1`
turns every right-click into a middle-click paste.

**Next step**
Pointer move/drag and the scroll wheel: send mousedown/mouseup separately with a throttled
mousemove, and map the wheel to xdotool buttons 4/5 and ydotool's wheel option.

## 2026-12-18 — M2: scroll wheel input

**What changed**
- New `InputEvent::Scroll { x, y, steps }` parsed from `t=scroll&x=..&y=..&n=..`; `n` must
  be a non-zero `i8` within ±10 (`MAX_SCROLL_STEPS`), so one request can't queue thousands
  of clicks.
- xdotool: `mousemove X Y click --repeat N 4|5`. ydotool: absolute move, then
  `mousemove --wheel -x 0 -y -N`.
- The page's click-coordinate math moved into a shared `at(e)` helper; a non-passive
  `wheel` listener banks deltas into ~100 px notches and posts them.
- Two new unit tests (bounds, including `-128`, and both argvs); still no new crates.

**Why this step**
Scrolling is the most-missed input after clicking: without it, a remote browser or
terminal is stuck on its first screen. It fits the existing one-request-per-event model, so
it shipped without touching the click path. Drag needs separate press/release events,
which is a bigger change to that model.

**Gotcha worth sharing**
Validating a signed count with `n.abs() <= 10` has a hidden bug: `parse::<i8>("-128")`
succeeds, and `(-128i8).abs()` overflows. Debug builds panic (killing that connection's
thread); release builds wrap to `-128`, which passes `<= 10`. `unsigned_abs()` returns
`128u8` and the check rejects it. Also, the three layers disagree on direction: browsers
report positive `deltaY` for down, X calls down button 5, and the kernel's `REL_WHEEL`
(what ydotool's `--wheel -y` emits) is positive for *up*, so ydotool needs a sign flip.

**Next step**
Pointer move/drag: split clicks into `t=down` / `t=up` (xdotool `mousedown`/`mouseup`,
ydotool `click 0x4?`/`0x8?`) plus a throttled `t=move` sent while a button is held.

## 2026-12-18 — M2: pointer drag (press, move, release)

**What changed**
- `InputEvent::Click` became `InputEvent::Button { x, y, button, press }` with
  `Press::{Click, Down, Up}`. `t=click|down|up` share one parser, and the ydotool code is
  `action flags | kernel button` (`0xC0` click, `0x40` press, `0x80` release). New
  `InputEvent::Move` (`t=move`).
- xdotool: `mousemove X Y mousedown|mouseup B`, and plain `mousemove X Y` for moves.
  ydotool reuses one `move_to` helper for clicks, moves and scrolls.
- The page now sends mousedown, mousemove (only while that button is held) and mouseup
  (listened for on `document`, so a release outside the frame still ends the drag) instead
  of a single click.
- Two new unit tests (drag parsing, drag argvs for both backends); 16 tests total, still no
  new crates.

**Why this step**
Drag was the last input type M2 was missing: selecting text, moving windows and using
sliders all need press and release as separate events.

**Gotcha worth sharing**
Splitting a click into two HTTP requests made ordering a correctness problem. The server
spawns a thread per connection and each `fetch` opens its own request, so `down` and `up`
can race and the `up` can be injected first. The remote button then stays held until the
next click. The existing typing path had the same latent bug: fast keystrokes could land out
of order. The fix is on the client. Chain every input request on one promise
(`queue = queue.then(...)`), so the next one starts only after the previous response.
That's sequential, and with process spawns of a few ms it's still fast. For moves, keep at
most one queued and have it read the *latest* position when its turn comes (`send` accepts a
function), so a slow `ydotool` drops intermediate points instead of replaying a backlog.

**Next step**
Hands-on check of M2 on a real X11 session and a Wayland session with `ydotoold` (clicks,
drag, wheel direction, keys), fix whatever turns up, then mark M2 done and start M3.

## 2026-12-18 — M2: run the xdotool path against a real X server (Xvfb)

**What changed**
- New test `xdotool_argvs_drive_a_real_x_server`. It starts a headless `Xvfb`, pushes
  query strings through `parse_input` → `Backend::commands` → the real `xdotool`, and
  checks with `getmouselocation` that the pointer lands at each click, drag end and
  scroll position. It also runs `ctrl+c`, `Return` and a `-` character.
- CI installs `xvfb` and `xdotool`. The test skips when either is missing, but fails
  instead of skipping when `CI` is set, so CI can't go green just because the tools were
  absent.
- `-displayfd 1` lets Xvfb pick a free display, and a `Drop` guard kills it even when an
  assertion fails. No production code changed, and no new crates.

**Why this step**
Until now, the tests only compared argv vectors with what I expected xdotool to accept. A
typo in a chained command (`mousemove X Y click --repeat N 4`) would pass them all. This is
the automatable part of M2's remaining "hands-on check". It runs on every push, not once.

**Gotcha worth sharing**
The first run failed: every `xdotool mousemove` returned success, and the pointer stayed at
the centre of the screen (320,240 on 640x480). Relative moves, `--screen` and `--window`
all did the same. The cause wasn't xdotool. By default an X server *resets* when its last
client disconnects, and in a test each `xdotool` call is the only client. Every move worked,
then the server reset and put the pointer back in the centre before the next command could
read it. `Xvfb -noreset` fixes it. On a real desktop the window manager stays connected, so
this never shows up there, only in a CI-style headless setup.

**Next step**
Hands-on check on a real X11 desktop and a Wayland session with `ydotoold` (button and key
delivery to an app, wheel direction on ydotool), then mark M2 done and start M3.

## 2026-12-18 — M2: check X11 button and key delivery with an xev client

**What changed**
- The Xvfb test now also starts `xev` (a 300x300 window at the origin) as the
  "application". It waits for the window with `xdotool search --sync`, injects the same
  query strings as before, then checks the exact ButtonPress/KeyPress sequence xev saw:
  `1, 1, 5, 5, 5, 4, 4, Control_L, c, Return, minus`.
- New helper `xev_presses` pulls button numbers and keysym names out of xev's output.
  It has its own unit test on a captured sample, so a parser bug can't hide a delivery bug.
- CI installs `x11-utils` (which ships `xev`). The test still fails instead of skipping on CI.
  No production code changed, and no new crates.

**Why this step**
The previous test proved the pointer *moved*, not that anything was *clicked* or *typed*.
A wrong button number (say, scroll mapped to 4 when it should be 5) or a lost key would
still have passed. This closes the X11 half of M2's remaining "button and key delivery to
an app" gap in CI. Only Wayland/ydotool and the page's JavaScript still need hands-on checks.

**Gotcha worth sharing**
Two things made this simpler than expected. First, I didn't need to focus the xev window
before typing: with no window manager running, the X server's default focus is
`PointerRoot`, so key events go to whatever window is under the pointer, and the earlier
clicks had already put it there. Second, to read xev's output reliably, don't kill xev.
Its stdout is a pipe, so C stdio may buffer it, and SIGKILL skips the flush. Kill the X
server instead. xev hits an X I/O error and exits normally through `exit()`, which flushes
everything it printed. Then read the pipe to EOF.

**Next step**
Hands-on check on a Wayland session with `ydotoold` (clicks, drag, wheel direction, keys)
and a quick pass on a real X11 desktop, then mark M2 done and start M3.

## 2026-12-18 — M2: test the /input safety gates through the real handler

**What changed**
- `handle` (and `respond`/`text`) now take any `Read + Write` instead of a `TcpStream`.
  `main` still passes the socket. Tests pass a small in-memory `Conn`, with no port and
  no network.
- Three new tests push raw HTTP requests through `handle`. They cover 200/404/405/400,
  `/input` returning 403 without `--input` and 403 without `X-Tailremote` (lower-case
  header names work too), and 400 for a bad event before any tool runs. A header placed
  past the 8 KiB head cap is ignored.
- CI now fails on clippy warnings (`-D warnings`) and on `cargo fmt --check`. Before, the
  format check was `continue-on-error`. 21 tests, still no new crates.

**Why this step**
The header gate is what keeps other websites from clicking on your desktop, yet only its
pieces (`read_head`, `route`) were tested. Nothing checked that `handle` wires them up in
the right order. Delete a guard, or move the unguarded `Route::Input` arm above the two
403 arms, and every old test still passed (the new ones fail). Wayland and the page's
JavaScript need a real session. This was the remaining part of M2 that CI can check.

**Gotcha worth sharing**
Making a socket handler testable in Rust takes one signature change: `TcpStream` →
`impl Read + Write`. The one wrinkle is `(&stream).take(n)`. It only compiles for
`TcpStream`, because `Read` is implemented for `&TcpStream`. With a generic stream, write
`(&mut stream).take(n)`. `Read` is implemented for `&mut R`, so the stream is borrowed
for the head and is still usable for the response afterwards. And these tests never
reach a request that would spawn `xdotool` or `import`, so they're safe to run on a
developer's live desktop.

**Next step**
Hands-on check on a Wayland session with `ydotoold` (clicks, drag, wheel direction, keys)
and on a real X11 desktop, then mark M2 done and start M3.

## 2026-12-18 — M2: run the page's JavaScript under Node against the server's parser

**What changed**
- New test `page_script_sends_events_the_server_accepts`. It slices the `<script>` out of
  the served page, puts a stub DOM in front of it (one fake `img`, `document`, `fetch`), fires
  mousedown/mousemove/mouseup, wheel and keydown events, and checks the exact `/input`
  requests the page sends: method, `X-Tailremote` header and query strings.
- Each of those query strings then goes through the server's own `parse_input`, so the page
  and the server can't drift apart on the protocol unnoticed.
- The case covers letterbox maths (a 1920x1080 frame in a 960x1000 box), a click in the
  letterbox bar being dropped, move coalescing, a release of a button that isn't held, wheel
  banking in pixels and lines, and Enter, `ctrl+c` and `é`. No production code changed, and
  no new crates. Node is preinstalled on GitHub's Ubuntu runners. The test skips without
  `node`, except on CI.

**Why this step**
The browser side was the last M2 code with no automated check. A typo in a query key or
the letterbox offset would only have shown up in the hands-on session. Now only Wayland
(`ydotoold` needs `/dev/uinput`, so root) and a real-desktop pass are left.

**Gotcha worth sharing**
You don't need jsdom or a headless browser to test a small inline script. Paste a stub
in front of it and run the result with `node -` on stdin. Classic-script top-level `let`/`const`
share one global scope, so the code you append after the page can still `await` the page's
own `queue` promise. I checked it bites: removing the `moveQueued` guard makes the test fail with two
`t=move` requests where one was expected. The page's input queue only drains on microtasks,
so every synchronous `fire()` lands before the first fetch, which is exactly how a fast mouse
behaves in a real browser.

**Next step**
Hands-on check on a Wayland session with `ydotoold` (clicks, drag, wheel direction, keys)
and on a real X11 desktop, then mark M2 done and start M3.

## 2026-12-18 — M2: shift+named keys, F1–F12 and punctuation shortcuts

**What changed**
- The page now adds `shift+` to named keys (`shift+Tab`), sends F1–F12, and spells
  punctuation in shortcuts as keysyms (`ctrl+/` → `ctrl+slash`) via a small `PUNCT` table.
- The ydotool evdev table gained F1–F12 (59–68, then 87/88) and the US punctuation keys.
- The Node page test fires shift+Tab, F5, ctrl+/ and a shifted `?`, and now also checks
  that every key request the page sends has a Wayland mapping. The Xvfb/xev test checks
  that `ctrl+slash` and `F5` arrive as `Control_L slash` and `F5`. No new crates.

**Why this step**
Before this, shift+Tab arrived as plain Tab (reverse focus didn't work), F-keys were dropped
by the page, and shortcuts like ctrl+/ (comment line in most editors) were sent as
`ctrl+/`, which the server's `[A-Za-z0-9_+]` keysym allow-list correctly rejected with a 400.
These are everyday keys for anyone using a remote editor or terminal, and they should work
before the hands-on M2 check, not be found during it.

**Gotcha worth sharing**
Shift is the odd one out among modifiers in the browser. With ctrl, `e.key` is still the
unshifted character (`/`), so you forward ctrl as a modifier. With shift, `e.key` is
already the shifted result (`?`), so forwarding shift as well would type shift+`?`.
So shift has to be forwarded only for named keys (Tab, arrows, F-keys) and dropped for
characters. Also, in the kernel's key codes F11 and F12 don't follow F10: F1–F10 are 59–68,
but F11/F12 are 87/88, added after the original 84-key AT layout. A `58 + n` formula is
wrong for exactly those two keys.

**Next step**
Hands-on check on a Wayland session with `ydotoold` (clicks, drag, wheel direction, keys)
and on a real X11 desktop, then mark M2 done and start M3.

## 2026-12-20 — M2: shortcuts on space and shifted punctuation

**What changed**
- The page's `PUNCT` table now covers space and the 21 shifted US symbols, so pressing
  ctrl with space, `?` or `+` sends `ctrl+space`, `ctrl+question` or `ctrl+plus`.
- The ydotool side has a new `unshifted` helper (`question` becomes shift plus `slash`). It
  also absorbs the old special case for uppercase letters. xdotool needed no change.
- The Node page test now presses alt with each of the 95 printable ASCII characters and
  checks that they map to 95 different Wayland key presses. Its stub `fetch` resolves URLs
  with `new URL`, as a browser does. The Xvfb/xev test checks that `ctrl+space` and
  `ctrl+question` arrive. Still 22 tests and no new crates.

**Why this step**
Reading the key path before the hands-on check showed that ctrl+space (autocomplete in many
editors) could not work: the page put a literal space in the query string. Shortcuts on
shifted symbols had the same gap in the table.

**Gotcha worth sharing**
I expected ctrl+space to fail with a 400, because a space isn't in the server's keysym
allow-list. The server never saw the space. Browsers trim trailing spaces from a URL before
sending it, so `/input?t=key&k=ctrl+ ` went out as `k=ctrl+`, which the allow-list accepts.
The test's stub `fetch` recorded the raw string, so it couldn't show this. Adding one
`new URL(...)` line to the stub did. The old test also tried only one punctuation shortcut,
`ctrl+/`, and passed while 22 of the 95 printable characters had no Wayland mapping. With an
input set that small, loop over all of it.

**Next step**
Hands-on check on a Wayland session with `ydotoold` (clicks, drag, wheel direction, keys)
and on a real X11 desktop, then mark M2 done and start M3.
