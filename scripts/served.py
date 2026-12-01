"""Which server answered a response, read from the Rust server's own log.

Rust and Rails send the same response headers, so a parity script can't tell
from the response alone who served it. The Rust server logs one line per
request with `served="rust"` or `served="proxy"` and the response's
`request_id` (its `X-Request-Context-Id`). `rust_served(headers)` looks the
response's id up in those lines. A response whose id no Rust server logged
went to Rails directly.

The Rust containers are `$CANVAS_RUST_SERVER_NAME` if set, else every running
`canvas-rust-test-server*`. Their logs are streamed in the background from
the first call on.

    import os, sys
    sys.path.insert(0, ...)  # rust/scripts
    from served import rust_served
    by_rust = rust_served(resp.headers)
"""
import os
import re
import subprocess
import threading
import time

_ANSI = re.compile(r"\x1b\[[0-9;]*m")
_LINE = re.compile(r'served="?(rust|proxy)"?.*?request_id="?([0-9a-f-]{36})"?')
_seen = {}
_cond = threading.Condition()
_started = False
# how long a miss waits for the line to arrive before it counts as Rails
MISS_WAIT = float(os.environ.get("SERVED_MISS_WAIT", "0.3"))


def _containers():
    name = os.environ.get("CANVAS_RUST_SERVER_NAME")
    if name:
        return [name]
    out = subprocess.run(["docker", "ps", "--format", "{{.Names}}"], capture_output=True, text=True).stdout
    return [n for n in out.split() if n.startswith("canvas-rust-test-server")]


def _follow(name):
    p = subprocess.Popen(["docker", "logs", "-f", "--since", "2m", name], stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, text=True, errors="replace")
    for line in p.stdout:
        m = _LINE.search(_ANSI.sub("", line))
        if m:
            with _cond:
                _seen[m.group(2)] = m.group(1)
                _cond.notify_all()


def _start():
    global _started
    with _cond:
        if _started:
            return
        _started = True
    for name in _containers():
        threading.Thread(target=_follow, args=(name,), daemon=True).start()
    time.sleep(0.5)


def _header(headers, name):
    if headers is None:
        return None
    if hasattr(headers, "getheader"):
        return headers.getheader(name)
    if hasattr(headers, "get"):
        v = headers.get(name)
        if v is None and isinstance(headers, dict):
            v = next((v for k, v in headers.items() if k.lower() == name), None)
        return v
    return None


def served_by(headers):
    """"rust", "proxy" (Rust handed it to Rails), or "rails" (sent to Rails directly)."""
    rid = _header(headers, "x-request-context-id")
    if rid is None:
        # a Rust binary from before it sent the header: only Rails sent it
        return "rust"
    _start()
    deadline = time.time() + MISS_WAIT
    with _cond:
        while rid not in _seen:
            left = deadline - time.time()
            if left <= 0:
                return "rails"
            _cond.wait(left)
        return _seen[rid]


def rust_served(headers):
    """True when the Rust server answered the response itself."""
    return served_by(headers) == "rust"
