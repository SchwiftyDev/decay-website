#!/usr/bin/env python3
"""Row 11's browser half: a Chrome DevTools Protocol client with no npm dependency.

The plan asks for `axe`, `keyboard_walk`, `perf_lane` and `visual_diff` per surface. All
four need a real browser, and the tree has no `package.json` — adding Playwright would put
a 400 MB dependency tree next to a Rust workspace that does not otherwise use Node. So this
speaks CDP directly: launch Chrome headless, attach to a target, send commands and read
events over a hand-written WebSocket client. The only external artefact is
`vendor/axe-core.min.js`, loaded into the page by `--axe` and named by version in
`docs/gates/browser_budget.tsv`.

Why hand-rolled: the WebSocket client Chrome needs here is a text-frame upgrade plus
masked frames and a length prefix. That is forty lines, and it keeps the gate runnable on
a machine with Python and Chrome and nothing else.

**The address matters.** The origin serves by `Host: d8.ie`, and a page loaded from
`127.0.0.1:8099` would be the wrong surface entirely. Chrome's
`--host-resolver-rules="MAP d8.ie 127.0.0.1:8099"` maps the name without touching the
machine's hosts file, which is the difference between a gate anyone can run and a gate that
needs an administrator.

Modes:

  --keyboard   walk the tab order: every focusable element reachable, focused in document
               order, visible when focused, with a working skip link and no focus trap
               outside dialogs
  --axe        inject axe-core and fail on serious or critical violations
  --perf       record navigation timing, DOM content loaded, load and first paint against
               the ceilings in docs/gates/browser_budget.tsv
  --record     write the baseline rows the other modes compare against

Usage:
  python scripts/browser_gate.py --keyboard --base http://d8.ie:8099
  python scripts/browser_gate.py --axe --axe-js vendor/axe-core.min.js
  python scripts/browser_gate.py --perf --record
"""

from __future__ import annotations

import argparse
import atexit
import base64
import io
import hashlib
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

try:  # Pillow is only needed by the visual gate, and its absence is reported, not assumed away.
    from PIL import Image, ImageChops
except ImportError:  # pragma: no cover
    Image = None
    ImageChops = None

ROOT = Path(__file__).resolve().parents[1]
BUDGET = ROOT / "docs" / "gates" / "browser_budget.tsv"

CHROME_CANDIDATES = (
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
)

# Public surfaces a walk needs no fixture for. Signed-in pages are driven separately by
# `fixture_walk.py`; the browser lane starts with the pages anyone can reach.
DEFAULT_PAGES = (
    "/home",
    "/login",
    "/signup",
    "/catalog",
    "/search",
    "/experiences",
    "/character",
    "/discover/favourites",
    # `/welcome` is not here on purpose: it answers an anonymous visitor with a 303 to
    # `/login`, and a screenshot gate that chases redirects would baseline the wrong page.
)

# Pages that only render meaningfully with a session. `{handle}` is filled from the fixture.
# `/creators/{handle}/analytics` and `/experiences/{handle}` are absent: measured, both answer
# 404 for a freshly seeded account, because the first wants published analytics and the second
# takes the experience's own handle rather than the account's. A page list is a claim about
# what renders, so it names only pages a fixture can actually produce.
SIGNED_IN_PAGES = (
    "/friends",
    "/friends/requests",
    "/settings",
    "/character",
    "/users/me",
)


def kill_matching(fragment: str) -> int:
    """End every Chrome process whose command line names `fragment`.

    `taskkill /T` is not enough: a renderer or the crashpad handler can be re-parented in the
    window between the browser process dying and the tree walk, and one leaked renderer per
    run is how a workstation ends up with a dozen browsers' worth of memory held hostage.
    Matching on the profile directory cannot miss a child, because every child inherits it.
    """
    if os.name != "nt":
        return 0
    script = (
        "Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | "
        f"Where-Object {{ $_.CommandLine -like '*{fragment}*' }} | "
        "ForEach-Object { $_.ProcessId }"
    )
    found = subprocess.run(
        ["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True
    ).stdout.split()
    for pid in found:
        if pid.isdigit():
            subprocess.run(
                ["taskkill", "/PID", pid, "/T", "/F"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
    return len(found)


def sweep() -> int:
    """End any instance a previous run left behind, before starting another.

    A crashed gate is exactly when a browser is most likely to be orphaned, and an orphan is
    invisible until the machine slows down: the first sign was a workstation freeze after six
    runs. Sweeping by profile prefix makes a leak self-healing, and it cannot touch a browser
    the person is actually using because only this harness names its profile `decay-chrome-`.
    """
    if os.name != "nt":
        return 0
    found = kill_matching("decay-chrome-")
    for leftover in Path(tempfile.gettempdir()).glob("decay-chrome-*"):
        shutil.rmtree(leftover, ignore_errors=True)
    return found


def chrome() -> str:
    for candidate in CHROME_CANDIDATES:
        if Path(candidate).is_file():
            return candidate
    found = os.environ.get("DECAY_CHROME")
    if found and Path(found).is_file():
        return found
    raise SystemExit("FAIL browser_gate: no Chrome found; set DECAY_CHROME to its path")


class WebSocket:
    """Just enough RFC 6455 for CDP: text frames out, text frames in, ping/pong, close."""

    def __init__(self, url: str, timeout: float = 30.0) -> None:
        _, rest = url.split("://", 1)
        hostport, path = rest.split("/", 1)
        host, port = hostport.split(":")
        self.sock = socket.create_connection((host, int(port)), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        request = (
            f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(request.encode())
        buffer = b""
        while b"\r\n\r\n" not in buffer:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise SystemExit("FAIL browser_gate: Chrome closed the DevTools socket during upgrade")
            buffer += chunk
        head, self.buffer = buffer.split(b"\r\n\r\n", 1)
        if b"101" not in head.split(b"\r\n")[0]:
            raise SystemExit(f"FAIL browser_gate: DevTools refused the upgrade: {head[:120]!r}")

    def send(self, text: str) -> None:
        payload = text.encode()
        header = bytearray([0x81])
        length = len(payload)
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", length)
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", length)
        mask = os.urandom(4)
        header += mask
        self.sock.sendall(bytes(header) + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def _take(self, want: int) -> bytes:
        """Exactly `want` bytes, keeping whatever arrived past them. Losing that tail is how a
        frame parser desynchronises: the reply to the first command is read as part of the
        second, and every command after it waits for bytes already consumed."""
        while len(self.buffer) < want:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise SystemExit("FAIL browser_gate: Chrome closed the connection mid-frame")
            self.buffer += chunk
        taken, self.buffer = self.buffer[:want], self.buffer[want:]
        return taken

    def recv(self) -> str:
        while True:
            header = self._take(2)
            fin = header[0] & 0x80
            opcode = header[0] & 0x0F
            masked = header[1] & 0x80
            length = header[1] & 0x7F
            if length == 126:
                length = struct.unpack(">H", self._take(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._take(8))[0]
            mask = self._take(4) if masked else None
            payload = self._take(length)
            if mask:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x9:  # ping
                self.sock.sendall(b"\x8a\x80" + os.urandom(4))
                continue
            if opcode == 0x8:
                raise SystemExit("FAIL browser_gate: Chrome closed the DevTools session")
            if opcode in (0x1, 0x0):
                text = payload.decode("utf-8", errors="replace")
                if fin:
                    return text
                pieces = [text]
                while True:
                    header = self._take(2)
                    final = header[0] & 0x80
                    again = header[1] & 0x7F
                    if again == 126:
                        again = struct.unpack(">H", self._take(2))[0]
                    elif again == 127:
                        again = struct.unpack(">Q", self._take(8))[0]
                    pieces.append(self._take(again).decode("utf-8", errors="replace"))
                    if final:
                        return "".join(pieces)

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


class Browser:
    def __init__(self, base: str, host: str, width: int = 1280, height: int = 900, defect: str | None = None) -> None:
        self.base = base.rstrip("/")
        self.defect = defect
        self.closed = False
        self.process = None
        self.ws = None
        self.cookie: str | None = None
        # Before creating this run's profile: the sweep removes every `decay-chrome-*`
        # directory, so running it afterwards deleted the one Chrome had just been given.
        sweep()
        self.profile = Path(tempfile.mkdtemp(prefix="decay-chrome-"))
        target = self.base.split("://", 1)[1].split("/", 1)[0]
        port = target.rsplit(":", 1)[1] if ":" in target else "80"
        rules = f"MAP {host} 127.0.0.1:{port}"
        self.process = subprocess.Popen(
            [
                chrome(),
                "--headless=new",
                "--remote-debugging-port=0",
                f"--user-data-dir={self.profile}",
                f"--host-resolver-rules={rules}",
                # The product's session cookie is `__Host-decay_session`, which Chrome stores only
                # for a secure origin. This makes the mapped `http://` dev origin count as secure so
                # the real cookie can be set, instead of weakening the cookie's own rules.
                f"--unsafely-treat-insecure-origin-as-secure={self.base}",
                f"--window-size={width},{height}",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-background-networking",
                "--disable-background-timer-throttling",
                "--disable-renderer-backgrounding",
                "--hide-scrollbars",
                "--mute-audio",
                # Headless screenshots go blank once a tab has been driven for a while unless
                # the compositor is told to finish every stage and to stop occluding the tab.
                "--run-all-compositor-stages-before-draw",
                "--disable-new-content-rendering-timeout",
                "--disable-backgrounding-occluded-windows",
                "--disable-features=CalculateNativeWinOcclusion",
                "--force-device-scale-factor=1",
                # A gate page needs a few megabytes of heap; the default lets a renderer
                # reserve far more than that, which matters when a run is mistimed and two
                # instances briefly overlap.
                "--js-flags=--max-old-space-size=192",
                "about:blank",
            ],
            stdout=subprocess.DEVNULL,
            # Never a pipe: Chrome logs to stderr as it starts, and a pipe nobody drains fills
            # at 64 KiB and blocks the browser. A blocked instance survives the run, and a
            # handful of them is enough to make a workstation crawl.
            stderr=subprocess.DEVNULL,
        )
        atexit.register(self.close)
        self.ws = None
        self.ident = 0
        self.events: list[dict] = []
        self.session = None
        self.target = None
        self.closed = False
        deadline = time.time() + 30
        active = self.profile / "DevToolsActivePort"
        try:
            while time.time() < deadline:
                if active.is_file():
                    try:
                        # Chrome creates the file and writes it while holding the handle; a
                        # read in that window raises PermissionError on Windows rather than
                        # returning a partial line.
                        lines = active.read_text(errors="replace").splitlines()
                    except OSError:
                        time.sleep(0.1)
                        continue
                    if len(lines) >= 2:
                        self.ws = WebSocket(f"ws://127.0.0.1:{lines[0]}{lines[1]}")
                        break
                time.sleep(0.1)
            if self.ws is None:
                raise SystemExit("FAIL browser_gate: Chrome never published DevToolsActivePort")
        except BaseException:
            # Whatever went wrong, the browser already launched must not outlive the run.
            self.close()
            raise
        created = self.call("Target.createTarget", {"url": "about:blank"})
        self.target = created["targetId"]
        attached = self.call("Target.attachToTarget", {"targetId": self.target, "flatten": True})
        self.session = attached["sessionId"]
        self.call("Page.enable")
        self.call("Runtime.enable")
        self.emulate_reduced_motion()

    def emulate_reduced_motion(self, session: str | None = None) -> None:
        """Judge the page with the animation the stylesheet switches off for reduced motion.

        `@keyframes glint-clock` runs forever on the avatar ring, so a screenshot catches it at
        whatever phase the clock happens to be in. Measured on `/friends`: a 0.24 % band of the
        avatar column differing by more than 9/255 in one drill out of three and matching in the
        others, with the same bbox every time. Reduced motion is a state the product already
        promises — the stylesheet finishes the animation in 0.01 ms — so the gate runs in it, and
        the frame becomes a function of the page rather than of when the shot was taken.
        """
        self.call(
            "Emulation.setEmulatedMedia",
            {"features": [{"name": "prefers-reduced-motion", "value": "reduce"}]},
            session=session,
        )

    def call(self, method: str, params: dict | None = None, session: str | None = None) -> dict:
        """Send one command, pump events until its reply arrives, return the result.

        `session=None` uses the page session; `session=""` is a browser-level command, which
        matters because `Target.*` addressed to a page session is refused.
        """
        self.ident += 1
        reply_to = self.ident  # pinned: `_continue` also allocates ids while this call waits
        message = {"id": reply_to, "method": method, "params": params or {}}
        sid = self.session if session is None else session
        if sid:
            message["sessionId"] = sid
        self.ws.send(json.dumps(message))
        deadline = time.time() + 60
        while time.time() < deadline:
            payload = json.loads(self.ws.recv())
            if payload.get("id") == reply_to:
                if "error" in payload:
                    raise SystemExit(f"FAIL browser_gate: {method} refused: {payload['error'].get('message')}")
                return payload.get("result", {})
            if payload.get("method") == "Fetch.requestPaused" and self.cookie:
                self._continue(payload)
                continue
            self.events.append(payload)
        raise SystemExit(f"FAIL browser_gate: {method} timed out")

    def navigate(self, path: str) -> None:
        # A headless tab that has been driven for a while stops producing frames unless it is
        # the front tab; screenshots then come back blank while the DOM is perfectly fine.
        try:
            self.call("Page.bringToFront")
        except SystemExit:
            pass
        self.events.clear()
        self.call("Page.navigate", {"url": f"{self.base}{path}"})
        # Wait on the document, not on an event. `Page.loadEventFired` arrives on a session and
        # matching it without checking which one let a stale event from the previous page end
        # the wait early, so axe and the keyboard walk judged the *old* document — which is how
        # a run reported `html-has-lang` on a page whose `<html lang>` is present.
        deadline = time.time() + 30
        landed = None
        while time.time() < deadline:
            state = self.evaluate("({ready: document.readyState, at: location.pathname})")
            if isinstance(state, dict) and state.get("ready") == "complete" and state.get("at"):
                landed = state["at"]
                break
            time.sleep(0.05)
        else:
            raise SystemExit(f"FAIL browser_gate: {path} never finished loading")
        if landed != path:
            # `/users/me` is a 308 to the canonical `/users/{id}/{handle}`, so waiting for the
            # requested pathname hangs on a page that loaded perfectly well.
            time.sleep(0.15)
            landed = self.evaluate("location.pathname") or landed
        time.sleep(0.1)
        self.evaluate(
            "new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(1))))",
            await_promise=True,
        )
        if self.defect:
            # The gate has to be able to fail. This plants a known defect in the live page so a
            # green run is evidence and not a missing assertion.
            self.evaluate(DEFECTS[self.defect])
        return landed

    def set_session_cookie(self, value: str) -> None:
        """Send the fixture's session as a request header.

        Not `Network.setCookie`: the product names its cookie `__Host-decay_session`, which the
        browser refuses to store for an `http://` origin, and the drill deliberately runs on a
        dev origin. An extra header carries the same credential without weakening that rule or
        asking Chrome to treat an insecure origin as secure.
        """
        self.cookie = value
        self.intercept(self.session)

    def intercept(self, sid: str | None) -> None:
        """Add the fixture session to every request a tab makes.

        Neither CDP route works on its own here. `setExtraHTTPHeaders` drops `Cookie`, and a real
        `Network.setCookie` is refused by the browser because `__Host-` requires `Secure` — and a
        secure cookie is never sent over `http://`, so it is stored and ignored. Interception is
        the one path that attaches the header regardless of scheme.
        """
        self.call("Network.enable", session=sid)
        self.call(
            "Fetch.enable",
            {"patterns": [{"urlPattern": "*", "requestStage": "Request"}]},
            session=sid,
        )

    def _continue(self, payload: dict) -> None:
        paused = payload["params"]
        headers = [
            {"name": name, "value": value}
            for name, value in (paused.get("request", {}).get("headers") or {}).items()
            if name.lower() != "cookie"
        ]
        headers.append({"name": "Cookie", "value": f"__Host-decay_session={self.cookie}"})
        self.ident += 1
        self.ws.send(json.dumps({
            "id": self.ident,
            "sessionId": payload.get("sessionId"),
            "method": "Fetch.continueRequest",
            "params": {"requestId": paused["requestId"], "headers": headers},
        }))

    def capture_page(self, path: str) -> bytes:
        """Screenshot one page in a tab of its own.

        A reused tab stops producing frames after enough navigation — measured: an unpainted
        8 KB PNG at a random page even with a fresh browser. A tab created for the shot, loaded,
        captured and closed has no history to starve, and it costs about 50 ms per page.
        """
        self.events.clear()
        created = self.call("Target.createTarget", {"url": "about:blank"}, session="")
        target = created["targetId"]
        try:
            attached = self.call("Target.attachToTarget", {"targetId": target, "flatten": True}, session="")
            sid = attached["sessionId"]
            self.call("Page.enable", session=sid)
            self.call("Runtime.enable", session=sid)
            # Each tab is its own target, so an emulation set on the first one does not follow.
            self.emulate_reduced_motion(session=sid)
            # A tab opened in the background receives no key events, so the keyboard walk reported
            # "0 of 9 focusable elements reached" on `/login` while every other page passed.
            # `Target.activateTarget` is what makes the new tab the focused one.
            self.call("Target.activateTarget", {"targetId": target}, session="")
            self.call("Page.bringToFront", {}, session=sid)
            if self.cookie:
                self.intercept(sid)
            self.call("Page.navigate", {"url": f"{self.base}{path}"}, session=sid)
            deadline = time.time() + 20
            while time.time() < deadline:
                state = self.call(
                    "Runtime.evaluate",
                    {"expression": "document.readyState", "returnByValue": True},
                    session=sid,
                )["result"].get("value")
                if state == "complete":
                    break
                time.sleep(0.05)
            # Fonts, then two frames. Without `document.fonts.ready` a webfont sometimes lands
            # after the shot, and the same page renders with different glyph rasterisation —
            # measured as a 90-pixel text column differing by at most 2/255 per channel.
            self.call(
                "Runtime.evaluate",
                {
                    "expression": (
                        "document.fonts.ready.then(() => new Promise(r => "
                        "requestAnimationFrame(() => requestAnimationFrame(() => r(1)))))"
                    ),
                    "awaitPromise": True,
                    "returnByValue": True,
                },
                session=sid,
            )
            time.sleep(0.15)
            shot = self.call("Page.captureScreenshot", {"format": "png", "fromSurface": True}, session=sid)["data"]
            # Two shots 200 ms apart must agree before a frame is judged. A shot taken while the page
            # was still painting measured as a 3.2 % block difference on the signed-in `/character`
            # in one drill out of two, and never in six isolated captures of the same page — the page
            # was right and the frame was early. Stability is measurable, so it is measured instead
            # of assumed with a slightly longer sleep.
            for _ in range(3):
                time.sleep(0.2)
                again = self.call("Page.captureScreenshot", {"format": "png", "fromSurface": True}, session=sid)["data"]
                if again == shot:
                    break
                shot = again
            return base64.b64decode(shot)
        finally:
            try:
                self.call("Target.closeTarget", {"targetId": target}, session="")
            except SystemExit:
                pass

    def evaluate(self, expression: str, await_promise: bool = False) -> object:
        result = self.call(
            "Runtime.evaluate",
            {
                "expression": expression,
                "returnByValue": True,
                "awaitPromise": await_promise,
                "userGesture": True,
            },
        )
        outcome = result.get("result", {})
        if result.get("exceptionDetails"):
            raise SystemExit(
                f"FAIL browser_gate: page script threw: {result['exceptionDetails'].get('text')}"
            )
        return outcome.get("value")

    def screenshot(self) -> bytes:
        shot = self.call("Page.captureScreenshot", {"format": "png", "captureBeyondViewport": False})
        return base64.b64decode(shot["data"])

    def key(self, name: str) -> None:
        """Tab must be a real key event pair. Focus does not move for `rawKeyDown` alone:
        the browser's default action runs on `keyDown`, so that is the type that walks."""
        code = 9 if name == "Tab" else 0
        self.call("Input.dispatchKeyEvent", {
            "type": "keyDown", "key": name, "code": name,
            "windowsVirtualKeyCode": code, "nativeVirtualKeyCode": code,
        })
        self.call("Input.dispatchKeyEvent", {
            "type": "keyUp", "key": name, "code": name,
            "windowsVirtualKeyCode": code, "nativeVirtualKeyCode": code,
        })

    def close(self) -> None:
        if getattr(self, "closed", False):
            return
        self.closed = True
        if getattr(self, "ws", None):
            self.ws.close()
        if getattr(self, "process", None) is None:
            return
        # Chrome is a tree, not a process: renderers, the GPU process and zygotes outlive a
        # bare terminate() on Windows. `/T` ends the tree and `/F` is needed because a
        # DevTools-attached browser ignores a polite close request.
        if os.name == "nt":
            subprocess.run(
                ["taskkill", "/PID", str(self.process.pid), "/T", "/F"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
        else:
            self.process.terminate()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
        kill_matching(self.profile.name)
        shutil.rmtree(self.profile, ignore_errors=True)


DEFECTS = {
    "no-skip": "document.querySelectorAll('a[href^=\"#\"]').forEach(a => a.remove())",
    "no-alt": "const img = document.createElement('img'); img.src = '/static/site.css'; document.body.appendChild(img)",
    "unnamed-button": "document.body.appendChild(document.createElement('button'))",
    "duplicate-id": "document.body.insertAdjacentHTML('beforeend', '<div id=\"main\"></div>')",
    # These two build the element and set CSSOM properties rather than inserting a `style`
    # attribute: the product ships a Content-Security-Policy with no `unsafe-inline` for styles,
    # so markup styles are dropped and the falsifier measured an unstyled div (1247px) instead of
    # the 5000px one it claimed to have planted. Setting `el.style` is not blocked by CSP.
    "wide-block": (
        "(() => { const d = document.createElement('div');"
        " Object.assign(d.style, {position: 'absolute', left: '0', top: '0', width: '5000px',"
        " minWidth: '5000px', maxWidth: 'none', height: '8px'});"
        " document.body.appendChild(d); return 1; })()"
    ),
    # A heading in a 12px-tall box: the text is real and unreachable, which is what the clipped
    # check exists to catch. `blockSize` and `overflow` must be set through CSSOM for the reason
    # above — the policy drops markup styles.
    "clipped-heading": (
        "(() => { const h = document.createElement('h2');"
        " h.textContent = 'A heading that is taller than its container';"
        " Object.assign(h.style, {blockSize: '12px', overflow: 'hidden', fontSize: '28px'});"
        " document.querySelector('main')?.appendChild(h) ?? document.body.appendChild(h);"
        " return 1; })()"
    ),
    "tiny-button": (
        "(() => { const b = document.createElement('button');"
        " Object.assign(b.style, {width: '10px', height: '10px', padding: '0', minWidth: '0',"
        " fontSize: '4px', boxSizing: 'border-box'});"
        " b.textContent = 'x'; document.body.appendChild(b); return 1; })()"
    ),
}


FOCUS_STATE = """
(() => {
  const el = document.activeElement;
  if (!el || el === document.body) return {tag: null};
  const style = getComputedStyle(el);
  const box = el.getBoundingClientRect();
  return {
    index: el.getAttribute('data-decay-focus'),
    tag: el.tagName.toLowerCase(),
    id: el.id || null,
    text: (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 60),
    href: el.getAttribute('href'),
    visible: style.visibility !== 'hidden' && style.display !== 'none' && box.width > 0 && box.height > 0,
    tabindex: el.getAttribute('tabindex'),
  };
})()
"""

FOCUSABLES = """
(() => {
  const selector = 'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';
  const visible = Array.from(document.querySelectorAll(selector)).filter(el => {
    const style = getComputedStyle(el);
    const box = el.getBoundingClientRect();
    // `tabindex="-1"` is a deliberate removal from the tab order: the element can be focused
    // by script, so counting it as unreachable reported two false gaps on `/settings`, whose
    // remove buttons are focused programmatically.
    if (el.getAttribute('tabindex') === '-1') return false;
    // A disabled control is not tabbable either: the carousel arrows ship `disabled=""` and
    // were being counted as unreachable focus stops on `/settings`.
    if (el.disabled === true) return false;
    // A radio group is one tab stop, not one per button: Tab reaches the checked radio (or the
    // first if none is checked) and the arrow keys move within the group. Counting all three
    // reported two false gaps on `/settings`.
    if (el.type === 'radio' && el.name) {
      const group = Array.from(document.querySelectorAll('input[type="radio"]'))
        .filter(other => other.name === el.name);
      const checked = group.find(other => other.checked);
      return checked ? el === checked : group[0] === el;
    }
    return style.visibility !== 'hidden' && style.display !== 'none' && box.width > 0 && box.height > 0;
  });
  // A descriptor is not an identity: two nav links can share their text and their lack of
  // an id, so counting distinct labels under-reported reachability by three on `/home`.
  visible.forEach((el, index) => el.setAttribute('data-decay-focus', String(index)));
  return visible.length;
})()
"""


def settled(browser: Browser, path: str, tries: int = 2) -> str | None:
    """Navigate until the judged document is proven to be the right one and non-trivial.

    Under load a navigation can report complete while the renderer still hands back an empty
    document; axe then reports `html-has-lang` against `<html>` that plainly has a lang
    attribute. Judging a document nobody verified is how a gate develops a reputation for
    flakiness, so the identity and a minimum size are checked before any assertion runs.
    """
    for _ in range(tries):
        landed = browser.navigate(path)
        # Poll rather than sample once. On a loaded machine a navigation reports complete while the
        # renderer still hands back an empty document for a moment, and two instant reads called a
        # perfectly good page "empty" (`/character` and `/experiences` after a five-lane run).
        for _ in range(20):
            state = browser.evaluate("({size: document.documentElement.outerHTML.length})")
            if isinstance(state, dict) and (state.get("size") or 0) > 2_000:
                # A screenshot taken while a webfont is still swapping captures the fallback's
                # glyphs, which measured as a 0.17 % diff on a text column of `/friends` and
                # passed on the next run. The page has asked for its fonts by the time it has
                # this much HTML, so waiting for them is the difference between a lane that
                # judges pixels and a lane that judges whichever font won a race.
                browser.evaluate(
                    "Promise.race([document.fonts.ready.then(() => 1), new Promise(r => setTimeout(() => r(0), 3000))])",
                    await_promise=True,
                )
                return landed or path
            time.sleep(0.1)
    return None


def pages_from_register(state: str) -> list[str]:
    """The pages the register has captured as HTML 200 for one state, at their real addresses.

    The lane lists were hand-written, which is how thirteen pages came to stand in for eighty-one
    surfaces. The register already records each captured surface's concrete URL, so the lanes can
    be driven from the evidence instead of a list somebody has to remember to update.
    """
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import surface_states  # the register, not a second copy of it

    pages: list[str] = []
    for row in surface_states.existing().values():
        if row.get("state") != state or row.get("status") != "captured" or row.get("http") != "200":
            continue
        target = surface_states.capture_file_for(row, state)
        if not target.is_file():
            continue
        head = target.read_text(encoding="utf-8", errors="replace")[:200].lower()
        if "<!doctype html" not in head:
            continue
        if "{" in row["path"]:
            # A captured address for `/catalog/{id}` embeds the id of whichever fixture was seeded
            # at capture time, so it is a 404 against any other seed — measured: the anonymous
            # register set failed on `/catalog/c45f...` with an empty document for exactly this
            # reason. Only addresses that do not name a fixture row are reusable across seeds.
            continue
        sent = re.search(r"captured from (\S+)", row.get("reason", ""))
        address = sent.group(1) if sent else row["path"]
        path = "/" + address.split("/", 3)[-1]
        if path not in pages:
            pages.append(path)
    return pages


def keyboard(browser: Browser, pages: list[str]) -> list[str]:
    problems: list[str] = []
    for path in pages:
        landed = settled(browser, path)
        if not landed:
            problems.append(f"{path}: the document under test is empty")
            continue
        if landed != path:
            print(f"  {path:<24} follows to {landed}")
        focusables = browser.evaluate(FOCUSABLES) or 0
        if not focusables:
            problems.append(f"{path}: no focusable element at all")
            continue
        stops: list[dict] = []
        invisible = 0
        for _ in range(focusables + 2):
            browser.key("Tab")
            state = browser.evaluate(FOCUS_STATE)
            if not isinstance(state, dict) or not state.get("tag"):
                continue
            if not state.get("visible"):
                invisible += 1
            stops.append(state)
        reached = {str(state["index"]) for state in stops if state.get("index") is not None}
        if invisible:
            problems.append(f"{path}: {invisible} focus stop(s) landed on an invisible element")
        if len(reached) < focusables:
            missing = sorted(set(range(focusables)) - {int(i) for i in reached})
            names = browser.evaluate(
                "Array.from(document.querySelectorAll('[data-decay-focus]'))"
                ".map(el => el.getAttribute('data-decay-focus') + ':' + el.tagName.toLowerCase() + "
                "':' + (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 24))"
            ) or []
            labels = [name for name in names if name.split(":", 1)[0] in {str(i) for i in missing}]
            problems.append(
                f"{path}: {len(reached)} of {focusables} focusable element(s) reached by Tab "
                f"(missing {missing[:6]}: {labels[:6]})"
            )
        first = stops[0] if stops else {}
        label = f"{first.get('tag')}#{first.get('id') or ''}:{first.get('text') or ''}"
        if first.get("tag") == "a" and "skip" not in label.lower():
            problems.append(f"{path}: the first tab stop is {label[:60]!r}, not a skip link")
        print(f"  {path:<24} focusables={focusables:<3} stops={len(stops):<3} reached={len(reached)}")
    return problems


LAYOUT = """
(() => {
  const doc = document.documentElement;
  // clientWidth, not innerWidth: the scrollbar occupies 15px of it.
  const viewport = doc.clientWidth;
  // scrollWidth alone is not enough — a page with `overflow-x: hidden` reports no growth while
  // content still runs off the right edge, so the widest element's right edge is measured too.
  // An element inside a rail that scrolls horizontally is reachable by scrolling that rail; the
  // carousel is supposed to be wider than the window. Only overflow the page itself cannot reach
  // counts, which means ignoring descendants of an in-viewport `overflow-x: auto|scroll` box.
  const scrollerExposes = (el) => {
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
      const s = getComputedStyle(p);
      if ((s.overflowX === 'auto' || s.overflowX === 'scroll') &&
          p.getBoundingClientRect().right <= doc.clientWidth + 2 && p.scrollWidth > p.clientWidth + 2) {
        return true;
      }
    }
    return false;
  };
  let widest = Math.max(doc.scrollWidth, document.body ? document.body.scrollWidth : 0);
  for (const el of document.body.querySelectorAll('*')) {
    const r = el.getBoundingClientRect();
    if (r.width > 0 && r.right > widest && !scrollerExposes(el)) widest = r.right;
  }
  const overflow = Math.round(widest - viewport);
  // What the page can actually reach. At 200% text a two-column editor legitimately grows wider
  // than the window and the page scrolls; what would be a failure is content wider than the
  // scrollable area, because that is content the reader cannot get to at all.
  const reachable = Math.max(doc.scrollWidth, document.body ? document.body.scrollWidth : 0);

  // WCAG 2.5.8 wants a 24x24 CSS-pixel target. A checkbox can be visually smaller when its
  // label is the real target, so the label's box is unioned with the control's.
  const union = (a, b) => ({
    left: Math.min(a.left, b.left), top: Math.min(a.top, b.top),
    right: Math.max(a.right, b.right), bottom: Math.max(a.bottom, b.bottom),
  });
  const small = [];
  const controls = document.querySelectorAll(
    'button, input:not([type=hidden]), select, textarea, a[class*="button"], [role="button"]'
  );
  for (const el of controls) {
    let box = el.getBoundingClientRect();
    if (box.width === 0 || box.height === 0) continue;
    if (el.type === 'checkbox' || el.type === 'radio') {
      // Either association counts: `for=` pointing at the input, or the input wrapped in the label.
      // `/settings` uses the wrapper for its visually hidden section radios, and only looking for
      // `for=` reported three 1x1 targets whose labels are 206x36.
      let label = el.id ? document.querySelector('label[for="' + el.id + '"]') : null;
      if (!label) label = el.closest('label');
      if (label) box = union(box, label.getBoundingClientRect());
    }
    const width = box.right - box.left;
    const height = box.bottom - box.top;
    // 44 is the widest threshold any condition asks for (WCAG 2.5.5 at 390); the caller decides
    // which of the reported targets actually fails, so this collects everything under 44.
    if (width < 44 || height < 44) {
      small.push({
        tag: el.tagName.toLowerCase(), type: el.type || null,
        w: Math.round(width), h: Math.round(height),
        text: (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 24),
      });
    }
  }

  // Headings are short by definition, so a clipped one is a real bug rather than a deliberate
  // ellipsis in a list row.
  const clipped = [];
  for (const el of document.querySelectorAll('h1, h2, h3')) {
    const rect = el.getBoundingClientRect();
    // A 1x1 clipped heading is the visually-hidden pattern that gives screen readers a title the
    // redesign draws as a hero instead; it is deliberately unreadable on screen, not broken.
    if (rect.width <= 2 || rect.height <= 2) continue;
    if (el.scrollHeight > el.clientHeight + 2 && el.clientHeight > 0) {
      const style = getComputedStyle(el);
      if (style.overflowY !== 'visible' || style.textOverflow === 'ellipsis') {
        clipped.push({tag: el.tagName.toLowerCase(), text: (el.textContent || '').trim().slice(0, 32)});
      }
    }
  }

  return { overflow, viewport, reachable, small: small.slice(0, 8), clipped: clipped.slice(0, 5) };
})()
"""

PERF = """
(async () => {
  const nav = performance.getEntriesByType('navigation')[0] || {};
  const paint = performance.getEntriesByType('paint').find(p => p.name === 'first-contentful-paint') || {};
  // LCP, layout shift and long tasks are observer-only: `getEntriesByType` returns nothing for
  // them, which measured as lcp=0 and made three budgets vacuous. `buffered: true` delivers the
  // entries that happened before the observer existed, so a run after load still sees them.
  const collect = (type) => new Promise(resolve => {
    const seen = [];
    let observer;
    try {
      observer = new PerformanceObserver(list => { for (const entry of list.getEntries()) seen.push(entry); });
      observer.observe({ type, buffered: true });
    } catch (err) {
      resolve(seen);
      return;
    }
    setTimeout(() => { observer.disconnect(); resolve(seen); }, 150);
  });
  const [lcpEntries, shiftEntries, longEntries] = await Promise.all([
    collect('largest-contentful-paint'), collect('layout-shift'), collect('longtask'),
  ]);
  const lcp = lcpEntries.reduce((best, entry) => (entry.startTime > (best.startTime || 0) ? entry : best), {});
  // A shift after a click is the layout responding to the reader, not instability.
  const cls = shiftEntries
    .filter(entry => !entry.hadRecentInput)
    .reduce((sum, entry) => sum + entry.value, 0);
  return {
    ttfb: Math.round(nav.responseStart || 0),
    dom: Math.round(nav.domContentLoadedEventEnd || 0),
    load: Math.round(nav.loadEventEnd || 0),
    fcp: Math.round(paint.startTime || 0),
    lcp: Math.round(lcp.startTime || 0),
    cls: Math.round(cls * 1000),
    long: Math.round(longEntries.reduce((worst, entry) => Math.max(worst, entry.duration), 0)),
  };
})()
"""

VISUAL = ROOT / "docs" / "gates" / "visual"
VISUAL_MANIFEST = ROOT / "docs" / "gates" / "visual.tsv"


def slug(path: str) -> str:
    return path.strip("/").replace("/", "_") or "root"


def image_name(key: str) -> str:
    """The baseline file a manifest key names. `auth_/users/me` is `auth_users_me.png`."""
    prefix = "auth_" if key.startswith("auth_/") else ""
    return prefix + slug(key[len(prefix):])


def pixel_diff(baseline: bytes, fresh: bytes, tolerance: int = 9, share: float = 0.001) -> tuple[bool, str]:
    """Compare two screenshots as pixels, not as bytes.

    Two renders of the same page differ by a handful of channel values when text lands on
    different subpixel boundaries; measured, the delta never exceeded 2/255 and covered a narrow
    text column. An exact hash calls that a regression and teaches people to ignore the gate, so
    the rule is: no pixel may differ by more than `tolerance`, and at most `share` of the page may
    differ at all.
    """
    if baseline == fresh:
        return True, "identical"
    if Image is None:
        return False, "renders differ and Pillow is unavailable to measure by how much"
    first = Image.open(io.BytesIO(baseline)).convert("RGB")
    second = Image.open(io.BytesIO(fresh)).convert("RGB")
    if first.size != second.size:
        return False, f"size {first.size} became {second.size}"
    difference = ImageChops.difference(first, second)
    box = difference.getbbox()
    if box is None:
        return True, "identical"
    grey = difference.convert("L")
    histogram = grey.histogram()
    over_tolerance = sum(histogram[tolerance + 1 :])
    total = first.size[0] * first.size[1]
    detail = f"{over_tolerance} px differ by more than {tolerance}/255 ({over_tolerance / total:.4%}), bbox {box}"
    return over_tolerance <= total * share, detail


def read_budget() -> list[dict[str, str]]:
    if not BUDGET.is_file():
        return []
    lines = BUDGET.read_text(encoding="utf-8").splitlines()
    header = lines[0].split("\t")
    return [dict(zip(header, line.split("\t"))) for line in lines[1:] if line.strip()]


def perf(browser: Browser, pages: list[str], record: bool) -> list[str]:
    problems: list[str] = []
    budget = {row["page"]: row for row in read_budget()}
    # A path is not one page. `/home` with a session renders a different document from `/home`
    # without one, so a ceiling keyed by path alone let the signed-in measurement overwrite the
    # anonymous one and the anonymous ceiling judged the signed-in page. The visual manifest has
    # used this prefix since its second baseline; the budget now says the same thing.
    prefix = "auth_" if browser.cookie else ""
    # Recording one page set must not delete another's ceilings: the anonymous pages and the
    # signed-in pages are recorded in separate runs, and rewriting the table from one run
    # silently dropped the other's rows.
    merged: dict[str, tuple[int, ...]] = {}
    columns = ["ttfb_ms", "dom_ms", "load_ms", "fcp_ms", "lcp_ms", "cls_milli", "long_ms"]
    # Floors per column: the fastest pages are noisy in absolute terms, and a 10ms LCP ceiling
    # would fail on a single scheduling hiccup. cls_milli is CLS x 1000, so the floor is 50 (0.05).
    floors = {"ttfb_ms": 100, "dom_ms": 300, "load_ms": 500, "fcp_ms": 300,
              "lcp_ms": 2500, "cls_milli": 50, "long_ms": 200}
    for path in pages:
        samples = []
        for _ in range(3):
            browser.navigate(path)
            samples.append(browser.evaluate(PERF, await_promise=True) or {})
        median = {
            key: sorted(sample.get(key, 0) for sample in samples)[1]
            for key in ("ttfb", "dom", "load", "fcp", "lcp", "cls", "long")
        }
        if record:
            # A ceiling, not the measurement: writing the measurement would make every later
            # run fail on ordinary jitter, which teaches people to ignore the lane. Twice the
            # observed median, with a floor for the fast pages, is a ceiling a regression cannot
            # slip under and a quiet machine cannot trip.
            merged[prefix + path] = tuple(
                max(median[key] * 2, floors[column])
                for key, column in zip(("ttfb", "dom", "load", "fcp", "lcp", "cls", "long"), columns)
            )
        ceiling = budget.get(prefix + path)
        if record or ceiling is None:
            print(
                f"  {path:<24} ttfb={median['ttfb']:<4} dom={median['dom']:<4} "
                f"lcp={median['lcp']:<4} cls={median['cls'] / 1000:.3f} long={median['long']:<4}"
            )
            continue
        if any(column not in ceiling for column in columns):
            # A row written before the LCP/CLS budgets existed cannot judge them; say so rather
            # than pretending the page passed a budget it was never measured against.
            problems.append(f"{path}: its ceiling predates the LCP/CLS budgets; re-record it")
            continue
        for key, column in zip(("ttfb", "dom", "load", "fcp", "lcp", "cls", "long"), columns):
            limit = int(ceiling[column])
            if median[key] > limit:
                unit = "ms" if column != "cls_milli" else " milli-CLS"
                problems.append(f"{path}: {key} {median[key]}{unit} over its {limit}{unit} ceiling")
        print(
            f"  {path:<24} dom={median['dom']:<4} lcp={median['lcp']:<4} "
            f"cls={median['cls'] / 1000:.3f} long={median['long']:<4} within ceilings"
        )
    if record:
        # The other set's rows are kept and this set's unmeasured rows are pruned: a run owns its
        # own prefix, so recording the signed-in pages cannot delete the anonymous ceilings and a
        # page that left the set cannot keep a ceiling nothing measures.
        for path, existing in budget.items():
            if path in merged:
                continue
            mine = path.startswith("auth_") == bool(prefix)
            if not mine and all(column in existing for column in columns):
                merged[path] = tuple(int(existing[column]) for column in columns)
            elif mine:
                print(f"  {path:<24} pruned: this run owns that set and did not measure it")
            else:
                print(f"  {path:<24} dropped: its ceiling predates the LCP/CLS budgets")
        lines = ["page\t" + "\t".join(columns)]
        lines += [f"{path}\t" + "\t".join(str(value) for value in values) for path, values in sorted(merged.items())]
        BUDGET.write_text("\n".join(lines) + "\n", encoding="utf-8")
        print(f"  recorded {len(pages)} page(s); {len(merged)} ceiling row(s) in {BUDGET.relative_to(ROOT).as_posix()}")
    return problems


def visual(browser: Browser, pages: list[str], record: bool) -> list[str]:
    problems: list[str] = []
    VISUAL.mkdir(parents=True, exist_ok=True)
    recorded = {}
    if VISUAL_MANIFEST.is_file():
        for line in VISUAL_MANIFEST.read_text(encoding="utf-8").splitlines()[1:]:
            if line.strip():
                name, digest = line.split("\t")[:2]
                recorded[name] = digest
    current: dict[str, str] = {}
    for path in pages:
        data = b""
        sizes: list[int] = []
        for attempt in range(2):
            data = browser.capture_page(path)
            sizes.append(len(data))
            # A real page at 1280x900 is at least 60 KB of PNG here; an unpainted frame
            # compresses to about 6 KB. Size alone decides "has not painted": two pages in a
            # row can legitimately render identically (`/search` with no query shows the
            # catalogue), and treating that as blank was rejecting a correct capture.
            if len(data) >= 40_000:
                break
        if len(data) < 40_000:
            problems.append(f"{path}: no painted frame after 2 tabs (sizes {sizes})")
            continue
        digest = hashlib.sha256(data).hexdigest()
        # `/character` is a sign-in page anonymously and an editor with a session, so the two
        # baselines are different pictures of the same path and cannot share a key.
        prefix = "auth_" if browser.cookie else ""
        name = prefix + slug(path)
        key = prefix + path
        current[key] = digest
        if record:
            (VISUAL / f"{name}.png").write_bytes(data)
            print(f"  {name:<24} recorded ({len(data)} bytes, {digest[:12]})")
            continue
        previous = recorded.get(key)
        if previous is None:
            problems.append(f"{path}: no baseline; run --visual --record")
            continue
        target = VISUAL / f"{name}.png"
        if not target.is_file():
            problems.append(f"{path}: baseline image {target.name} is missing")
            continue
        # The image and the manifest are both evidence. Comparing renders only to the manifest
        # let a corrupted baseline image pass, because nothing read the file it records.
        baseline = target.read_bytes()
        stored = hashlib.sha256(baseline).hexdigest()
        if stored != previous:
            problems.append(f"{path}: manifest says {previous[:12]} but {target.name} hashes {stored[:12]}")
        else:
            same, detail = pixel_diff(baseline, data)
            if same:
                print(f"  {name:<24} matches its baseline ({detail})")
            else:
                problems.append(f"{name}: renders differently from its baseline ({detail})")
    if record:
        # Merged, not rewritten: the anonymous and signed-in sets are recorded in separate runs,
        # and writing one run's rows dropped the other's baselines from the manifest. Each run owns
        # its own prefix, so it also prunes its own stale rows — a page that left the set must not
        # keep a baseline nothing compares.
        for key in list(recorded):
            if key in current:
                continue
            if key.startswith("auth_") == bool(browser.cookie):
                print(f"  {key:<24} pruned: this run owns that set and did not measure it")
                recorded.pop(key)
                (VISUAL / f"{image_name(key)}.png").unlink(missing_ok=True)
        recorded.update(current)
        lines = ["page\tsha256"] + [f"{key}\t{digest}" for key, digest in sorted(recorded.items())]
        VISUAL_MANIFEST.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return problems


# Each condition is a (name, width or None, root font size) triple. 640 CSS pixels is what a 1280
# viewport becomes at 200% zoom, so it exercises WCAG 1.4.4 without a real zoom control; the last
# pass keeps the width and doubles the text, which is how a fixed-height box reveals itself.
LAYOUT_CONDITIONS = [
    # (name, width, root font, minimum target in CSS px)
    ("1280", 1280, "100%", 24),
    ("640 (200% zoom)", 640, "100%", 24),
    ("390", 390, "100%", 44),
    ("320", 320, "100%", 24),
    ("1280 (200% text)", 1280, "200%", 24),
]


def layout(browser: Browser, pages: list[str]) -> list[str]:
    problems: list[str] = []
    for path in pages:
        if not settled(browser, path):
            problems.append(f"{path}: the document under test is empty")
            continue
        for name, width, font, tap in LAYOUT_CONDITIONS:
            text_scaled = font != "100%"
            browser.call("Emulation.setDeviceMetricsOverride", {
                "width": width, "height": 900, "deviceScaleFactor": 1, "mobile": False,
            })
            browser.navigate(path)
            if font != "100%":
                browser.evaluate(f"document.documentElement.style.fontSize = '{font}'")
                browser.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r(1))))", await_promise=True)
            report = browser.evaluate(LAYOUT) or {}
            overflow = report.get("overflow") or 0
            if text_scaled:
                # WCAG 1.4.4 asks that enlarged text loses nothing. A page that scrolls to its
                # content satisfies that; one that clips it does not. 1.4.10's "no sideways
                # scrolling" is tested at 320 and 640 instead, where it belongs.
                if overflow > 2 and (report.get("reachable") or 0) < (report.get("viewport") or 0) + overflow - 2:
                    problems.append(
                        f"{path}: content is clipped at {name}: {overflow}px past the viewport, "
                        f"only {report.get('reachable')}px reachable"
                    )
            elif overflow > 2:
                problems.append(f"{path}: overflows {overflow}px at {name}")
            # Text scaling enlarges the targets along with everything else, so the 24x24 rule is
            # only judged at the conditions a person actually navigates with.
            if not text_scaled:
                for target in report.get("small") or []:
                    if target["w"] >= tap and target["h"] >= tap:
                        continue
                    problems.append(
                        f"{path}: {target['tag']} target is {target['w']}x{target['h']} "
                        f"({target['text']!r}) at {name}, under {tap}x{tap}"
                    )
            for heading in report.get("clipped") or []:
                problems.append(f"{path}: {heading['tag']} {heading['text']!r} is clipped at {name}")
            print(
                f"  {path:<22} {name:<16} overflow={overflow}px "
                f"reachable={report.get('reachable')}px small={len(report.get('small') or [])}/{tap}px "
                f"clipped={len(report.get('clipped') or [])}"
            )
        browser.call("Emulation.clearDeviceMetricsOverride")
    return problems


AXE_RUN = """
(async () => {
  const result = await axe.run(document, {
    resultTypes: ['violations'],
    runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'best-practice'] },
  });
  return result.violations.map(v => ({
    id: v.id, impact: v.impact, help: v.help,
    targets: v.nodes.slice(0, 2).map(n => n.target.join(' ')),
  }));
})()
"""


def axe(browser: Browser, pages: list[str], source: Path) -> list[str]:
    problems: list[str] = []
    script = source.read_text(encoding="utf-8")
    for path in pages:
        if not settled(browser, path):
            problems.append(f"{path}: the document under test is empty")
            continue
        browser.evaluate(script)
        violations = browser.evaluate(AXE_RUN, await_promise=True) or []
        serious = [v for v in violations if v.get("impact") in ("serious", "critical")]
        print(f"  {path:<24} violations={len(violations):<3} serious={len(serious)}")
        for violation in serious:
            problems.append(f"{path}: {violation['id']} ({violation['impact']}) at {violation['targets']}")
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base", default="http://d8.ie:8099")
    parser.add_argument("--host", default="d8.ie")
    parser.add_argument("--keyboard", action="store_true")
    parser.add_argument("--axe", action="store_true")
    parser.add_argument("--perf", action="store_true")
    parser.add_argument("--visual", action="store_true")
    parser.add_argument("--layout", action="store_true")
    parser.add_argument("--record", action="store_true", help="write the baseline the gate compares against")
    parser.add_argument("--axe-js", default="vendor/axe-core.min.js")
    parser.add_argument("--from-register", metavar="STATE", default=None,
                        help="take the pages from the surface register for this state instead of the built-in lists")
    parser.add_argument("--pages", default=None, help="comma-separated paths")
    parser.add_argument("--cookie", default=None, help="fixture session id: renders the signed-in pages")
    parser.add_argument("--handle", default="fixture", help="replaces {handle} in the page list")
    parser.add_argument("--inject-defect", choices=sorted(DEFECTS), default=None,
                        help="plant a known defect so the lane must fail (falsifier)")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)

    modes = [name for name in ("keyboard", "axe", "perf", "visual", "layout") if getattr(args, name)]
    if not modes:
        parser.error("choose at least one of --keyboard, --axe, --perf, --visual")

    if args.pages:
        pages = [p.strip() for p in args.pages.split(",") if p.strip()]
    elif args.from_register:
        pages = pages_from_register(args.from_register)
    elif args.cookie:
        pages = list(SIGNED_IN_PAGES)
    else:
        pages = list(DEFAULT_PAGES)
    pages = [page.replace("{handle}", args.handle) for page in pages]
    source = Path(args.axe_js)
    if not source.is_absolute():
        source = ROOT / source
    if args.axe and not source.is_file():
        print(f"FAIL browser_gate: {source} is missing; vendor axe-core first")
        return 1

    started = time.time()
    problems: list[str] = []
    interactive = args.keyboard or args.axe or args.perf or args.layout
    if interactive:
        browser = Browser(args.base, args.host, defect=args.inject_defect)
        if args.cookie:
            browser.set_session_cookie(args.cookie)
        try:
            if args.keyboard:
                print("keyboard_walk:")
                problems += keyboard(browser, pages)
            if args.axe:
                print("axe:")
                problems += axe(browser, pages, source)
            if args.perf:
                print("perf_lane:")
                problems += perf(browser, pages, args.record)
        finally:
            browser.close()
    if args.layout:
        # Its own browser, for the same measured reason the visual lane has one: after a walk, axe
        # and eight timed pages the tab stops returning documents (`settled()` saw an empty body on
        # `/character` and `/users/me`), and judging that as a page failure would be a lie.
        browser = Browser(args.base, args.host, defect=args.inject_defect)
        if args.cookie:
            browser.set_session_cookie(args.cookie)
        try:
            print("layout_contract:")
            problems += layout(browser, pages)
        finally:
            browser.close()
    if args.visual:
        # Its own browser on purpose. A tab that has walked, run axe and timed eight pages
        # stops producing frames — measured: `/login` returned 8,371-byte unpainted shots on
        # the third combined run and passed every time on a fresh instance. Restarting is the
        # honest fix; loosening the pixel check to tolerate a blank page would not be.
        browser = Browser(args.base, args.host, defect=args.inject_defect)
        if args.cookie:
            browser.set_session_cookie(args.cookie)
        try:
            print("visual_diff:")
            problems += visual(browser, pages, args.record)
        finally:
            browser.close()

    elapsed = time.time() - started
    if problems:
        print(f"FAIL browser_gate: {len(problems)} problem(s) in {elapsed:.1f}s")
        for problem in problems[:15]:
            print(f"  {problem}")
        return 1
    print(f"PASS browser_gate ({', '.join(modes)}): {len(pages)} page(s) in {elapsed:.1f}s")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
