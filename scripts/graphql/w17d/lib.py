"""Shared bits of the graphql-d gate 1 scripts."""
import json, os, re, sys, urllib.request, urllib.error
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", ".."))
from served import rust_served  # noqa: E402

DOCS = os.environ.get("W17D_DOCS", "")


def doc(name):
    return open(os.path.join(DOCS, name)).read()


def post(base, pid, op, query, variables, accept_json=True):
    body = json.dumps({"operationName": op, "query": query, "variables": variables}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if accept_json:
        h["Accept"] = "application/json"
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(base + "/api/graphql", data=body, method="POST", headers=h)
    try:
        r = urllib.request.urlopen(req, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), r.headers


def norm(text, subs=()):
    for a, b in subs:
        text = text.replace(a, b)
    text = re.sub(r'"error_report_id":\s*"?\d+"?', '"error_report_id":"X"', text)
    return text


class Run:
    def __init__(self, rails, rust):
        self.rails, self.rust = rails.rstrip("/"), rust.rstrip("/")
        self.ok = self.n = self.by_rust = 0
        self.verbose = "-v" in sys.argv

    def pair(self, name, a, b, subs_a=(), subs_b=()):
        """a, b: (pid, op, query, variables) for Rails and for Rust."""
        ra = post(self.rails, *a)
        rb = post(self.rust, *b)
        na, nb = norm(ra[1], subs_a), norm(rb[1], subs_b)
        try:
            same = ra[0] == rb[0] and json.loads(na) == json.loads(nb) and list(json.loads(na)) == list(json.loads(nb))
        except ValueError:
            same = ra[0] == rb[0] and na == nb
        by = rust_served(rb[2])
        self.n += 1
        self.ok += same
        self.by_rust += bool(by)
        print(("SAME " if same else "DIFF ") + f"{name}: {ra[0]}/{rb[0]} {'rust' if by else 'PROXY'}")
        if not same or self.verbose:
            print("  rails:", na[:2000])
            print("  rust: ", nb[:2000])
        return same

    def same(self, name, pid, op, query, variables):
        return self.pair(name, (pid, op, query, variables), (pid, op, query, variables))

    def done(self):
        print(f"SUMMARY {self.ok}/{self.n} identical, {self.by_rust} served by Rust")
        sys.exit(0 if self.ok == self.n else 1)


def rust_const(path, name):
    """The text of `const NAME: &str = r#"..."#;` in a Rust source file."""
    src = open(path).read()
    m = re.search(r'const %s: &str = r#"(.*?)"#;' % re.escape(name), src, re.S)
    return m.group(1)


def src(name):
    return os.path.join(DOCS, "..", name)
