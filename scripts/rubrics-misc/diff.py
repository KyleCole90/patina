#!/usr/bin/env python3
"""Gate 1 driver: diff.py RAILS RUST CASES.json < setup.json

Each case is {"name", "method", "path", "who", "body"?, "headers"?, "form"?}.
`{x}` in a path or body is the setup's value for side a (Rails) or b
(Rust); `{root}`-style keys outside a side are shared. Status, the headers
that matter and the body are compared after both sides' ids are replaced
by their names."""
import difflib, html.parser, json, re, sys, urllib.request, urllib.error

rails, rust, cases_path = sys.argv[1], sys.argv[2], sys.argv[3]
s = json.load(sys.stdin)
cases = json.load(open(cases_path))
HEADERS = ["content-type", "location", "cache-control", "pragma", "x-frame-options", "content-disposition", "www-authenticate"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def fill(t, side):
    vals = dict((k, v) for k, v in s.items() if not isinstance(v, dict))
    vals.update(s[side])
    return re.sub(r"\{(\w+)\}", lambda m: str(vals[m.group(1)]), t)

def fetch(base, c, side):
    h = {"Host": "127.0.0.1:3000", "Accept": c.get("accept", "text/html"), "User-Agent": "gate1"}
    h.update(c.get("headers", {}))
    who = c.get("who")
    if who:
        pid = s[side].get(who) if who in s[side] else s[who]
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    data = None
    if "body" in c:
        data = fill(json.dumps(c["body"]), side).encode()
        h["Content-Type"] = "application/json"
    elif "form" in c:
        data = fill(c["form"], side).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    elif "raw" in c:
        data = fill(c["raw"]["data"], side).encode()
        h["Content-Type"] = fill(c["raw"]["type"], side)
    req = urllib.request.Request(base + fill(c["path"], side), data=data, method=c.get("method", "GET"), headers=h)
    try:
        r = opener.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hs = {k: r.headers.get(k) for k in HEADERS if r.headers.get(k) is not None}
    return r.status, hs, r.read().decode("utf-8", "replace")

def names(side):
    out = []
    for k, v in s.items():
        if isinstance(v, int) and v > 99:
            out.append((str(v), k.upper()))
    for k, v in s[side].items():
        if isinstance(v, int) and v > 99:
            out.append((str(v), k.upper()))
    return sorted(out, key=lambda kv: -len(kv[0]))

class Tree(html.parser.HTMLParser):
    """One line per element and text node (page-parity's normal form)."""
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.lines, self.depth = [], 0

    def handle_starttag(self, tag, attrs):
        parts = []
        for k, v in sorted(attrs):
            v = " ".join((v or "").split())
            if tag == "meta" and k == "content" and re.match(r"^[A-Za-z0-9+/=]{40,}$", v):
                v = "<volatile>"
            if tag == "path" and k == "d":
                v = "<path data>"
            parts.append(f'{k}="{v}"')
        self.lines.append("  " * self.depth + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1

    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)

    def handle_data(self, data):
        text = " ".join(data.split())
        if text:
            self.lines.append("  " * self.depth + json.dumps(text))


def norm(x, side):
    if isinstance(x, dict):
        x = json.dumps(x, sort_keys=True)
    # per-user values that differ between the sides' users
    x = re.sub(r'"(anonymous_id|current_user_uuid|current_user_usage_metrics_id|user_cache_key)":"[^"]*"', r'"\1":"USERVAL"', x)
    if x.lstrip().startswith("<!DOCTYPE") or "<html" in x[:200]:
        t = Tree()
        t.feed(x)
        x = "\n".join(t.lines)
    elif x[:1] in "{[":
        try:
            x = json.dumps(json.loads(x), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    x = x.replace("http://www.w3.org/2000/svg", "SVGNS")
    for v, k in names(side):
        x = re.sub(rf"(?<![0-9A-Za-z.%]){v}(?![0-9A-Za-z%]|\.[0-9])", k, x)
    # created rows and small ids get no setup name; row diffs cover them
    x = re.sub(r'"id":\d+', '"id":ID', x)
    x = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "TIME", x)
    x = re.sub(r"\b([a-z]+)([ab])\b", lambda m: m.group(1) + "X" if m.group(1) in ("teacher", "student") else m.group(0), x)
    x = re.sub(r"\b(Course|AG|GC|G) [ab]\b", r"\1 X", x)
    x = x.replace("canvas-test-server-18:3000", "HOST").replace("canvas-rust-test-server-18:3000", "HOST").replace("127.0.0.1:3000", "HOST")
    return x

same = diff = 0
for c in cases:
    ra = fetch(rails, c, "a")
    ru = fetch(rust, c, "b")
    na = (ra[0], {k: norm(v, "a") for k, v in ra[1].items()}, norm(ra[2], "a"))
    nu = (ru[0], {k: norm(v, "b") for k, v in ru[1].items()}, norm(ru[2], "b"))
    if na == nu:
        same += 1
        print(f"SAME {c['name']}: {ra[0]}")
    else:
        diff += 1
        print(f"DIFF {c['name']}:\n  rails {na[0]} {na[1]}\n  rust  {nu[0]} {nu[1]}")
        if na[2] != nu[2]:
            d = list(difflib.unified_diff(na[2].split("\n"), nu[2].split("\n"), "rails", "rust", n=1, lineterm=""))
            print("    " + "\n    ".join(l[:300] for l in d[2:60]))
            if "\n" not in na[2] and "\n" not in nu[2]:
                la, lu = na[2], nu[2]
                i = next((i for i, (a, b) in enumerate(zip(la, lu)) if a != b), min(len(la), len(lu)))
                print(f"    first difference at {i}: rails=...{la[max(0, i - 120):i + 120]}... rust=...{lu[max(0, i - 120):i + 120]}...")
            # long lines (the ENV script): the ENV keys whose values differ
            for la, lu in zip(na[2].split("\n"), nu[2].split("\n")):
                if la != lu and "ENV = " in la and "ENV = " in lu:
                    def env_of(x):
                        try:
                            return json.JSONDecoder().raw_decode(json.loads(x.strip()).split("ENV = ", 1)[1])[0]
                        except Exception:
                            return None
                    ja, ju = env_of(la), env_of(lu)
                    i = next((i for i, (a, b) in enumerate(zip(la, lu)) if a != b), min(len(la), len(lu)))
                    print(f"    first difference at {i}: rails=...{la[max(0, i - 80):i + 80]}... rust=...{lu[max(0, i - 80):i + 80]}...")
                    if isinstance(ja, dict) and isinstance(ju, dict):
                        for k in sorted(set(ja) | set(ju)):
                            if ja.get(k) != ju.get(k):
                                print(f"    ENV[{k}]: rails={json.dumps(ja.get(k))[:200]} rust={json.dumps(ju.get(k))[:200]}")
print(f"{same} of {same + diff} identical")
