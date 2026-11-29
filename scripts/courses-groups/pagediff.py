"""Shared gate 1 helpers for courses-groups: runner setup, GET with a
test pseudonym, and a whole-page DOM + ENV normalization."""
import html.parser, json, re, subprocess, urllib.error, urllib.request

import sys
SLOT = int(sys.argv[1])
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
HEADERS = ["content-type", "cache-control", "pragma", "x-frame-options", "location"]

def setup(script, *args):
    name = "/tmp/w13cg_" + script.replace("/", "_")
    subprocess.run(["docker", "cp", script, f"{RC}:{name}"], check=True)
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", name, *args], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
opener = urllib.request.build_opener(NoRedirect())

def get(base, path, pseudonym):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if pseudonym:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = "x-request-context-id" not in {k.lower() for k in r.headers.keys()}
    return r.status, {k: r.headers.get(k) for k in HEADERS}, r.read().decode("utf-8", "replace"), served

class Dom(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.lines, self.depth, self.script = [], 0, False
    def handle_starttag(self, tag, attrs):
        parts = []
        for k, v in sorted(attrs):
            v = " ".join((v or "").split())
            if k == "value" and dict(attrs).get("name") == "authenticity_token":
                v = "<csrf>"
            v = re.sub(r"token=[A-Za-z0-9._-]+", "token=<jwt>", v)
            parts.append(f'{k}="{v}"')
        self.lines.append("  " * self.depth + f"<{tag} {' '.join(parts)}>")
        self.script = tag == "script"
        if tag not in self.VOID:
            self.depth += 1
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        self.script = False
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
    def handle_data(self, data):
        t = " ".join(data.split())
        if self.script and "ENV = {" in t:
            t = "<ENV>"
        if t:
            self.lines.append("  " * self.depth + t)

ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
def norm(body):
    m = ENV_RE.search(body)
    env = json.loads(m.group(1)) if m else None
    if env:
        for k in ("csp", "request_id", "session_id"):
            env.pop(k, None)
    d = Dom(); d.feed(body)
    return d.lines + [json.dumps(env, indent=0)]


def compare(name, path, who, expect_rust):
    """Prints one result line; returns True when identical."""
    import difflib
    a, b = get(RAILS, path, who), get(RUST, path, who)
    la, lb = norm(a[2]), norm(b[2])
    checks = [("status", a[0] == b[0]), ("headers", a[1] == b[1]), ("body", la == lb), ("served", b[3] == expect_rust)]
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"{name} ({'rust' if b[3] else 'fallback'}) {bad}")
    if "headers" in bad:
        print("  rails", a[1], "\n  rust ", b[1])
    if "body" in bad:
        print("\n".join(list(difflib.unified_diff(la, lb, lineterm="", n=1))[:40]))
    return not bad
