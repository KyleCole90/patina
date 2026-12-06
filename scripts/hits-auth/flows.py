#!/usr/bin/env python3
"""Gate 1 driver for hits-auth: multi-step flows (a cookie jar per side).
Usage: flows.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Each flow runs on a restored snapshot of the seeded DB, once per side, and
compares every step's status, headers and body, plus the full DB diff.
Random values (nonces, the state JWT's nonce claim, error report request
ids, hostnames, pids) are masked; everything else must match."""
import base64, http.cookies, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import cases as C
try:
    from served import served_by
except Exception:
    served_by = None

caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
NOW = os.environ.get("TEST_NOW", "2026-12-05T12:00:00.000000Z")
HEADERS = ["content-type", "location", "cache-control", "pragma", "content-disposition", "www-authenticate"]


def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    return json.loads([l for l in out.splitlines() if l.startswith("{")][-1])


def _redis_db():
    m = re.search(r'(\d+)$', DB)
    return str(int(m.group(1)) + 1)


def snapshot_db():
    raw = subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "pg_dump", "-U", "postgres", "-d", DB, "--data-only",
                                   "--exclude-table=public.schema_migrations", "--exclude-table=public.ar_internal_metadata",
                                   "--exclude-table=public.switchman_shards"], text=True, stderr=subprocess.DEVNULL)
    return re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', raw)


def restore_db(snap):
    trunc = ("SET session_replication_role = 'replica';\n"
             "DO $$ DECLARE r record; has_rows boolean; BEGIN "
             "FOR r IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname = 'public' "
             "AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards') LOOP "
             "EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.%I LIMIT 1)', r.schemaname, r.tablename) INTO has_rows; "
             "IF has_rows THEN EXECUTE format('DELETE FROM %I.%I', r.schemaname, r.tablename); END IF; "
             "END LOOP; END $$;\n")
    subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"],
                   input=trunc + snap + "\nSET session_replication_role = 'origin';\n", text=True, stdout=subprocess.DEVNULL, check=True)
    subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", _redis_db(), "FLUSHDB"], stdout=subprocess.DEVNULL, check=True)


def dump_tables(raw=None):
    raw = raw if raw is not None else snapshot_db()
    out = {}
    for m in re.finditer(r'COPY public\.(\S+) \(([^)]+)\) FROM stdin;\n(.*?)\\\.\n', raw, re.S):
        out[m.group(1)] = (m.group(2), sorted(m.group(3).splitlines()))
    return out


MASK = {"backtrace", "uuid", "request_context_id", "crypted_password", "password_salt", "persistence_token",
        "single_access_token", "perishable_token", "lti_id"}


def masked(cols, lines):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        if "data" in names:
            i = names.index("data")
            if i < len(f):
                f[i] = re.sub(r'(hostname|pid|request_id|session_id|REMOTE_ADDR|hash): [^\\]*', r'\1: M', f[i])
        out.append("\t".join(f))
    return sorted(out)


def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        la, lb = masked(cols, ta.get(t, ("", []))[1]), masked(cols, tb.get(t, ("", []))[1])
        if la != lb:
            probs.append(f"table {t}:\n      R: {[l for l in la if l not in lb][:3]}\n      S: {[l for l in lb if l not in la][:3]}")
    return probs


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


class Side:
    def __init__(self, base, s):
        self.base, self.s, self.jar, self.log = base, s, {}, []

    def req(self, method, path, form=None, who=None, headers=None, json_body=None, token=None, accept="text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"):
        h = {"Host": "www.example.com", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
             "X-Canvas-Test-Domain-Root-Account": str(self.s["root"]), "Accept": accept, "User-Agent": "hits-auth-gate1"}
        if who:
            h["X-Canvas-Test-Pseudonym"] = str(self.s[who + "_p"])
        if token:
            h["Authorization"] = "Bearer " + self.s[token]
        if self.jar:
            h["Cookie"] = "; ".join(f"{k}={v}" for k, v in self.jar.items())
        h.update(headers or {})
        data = None
        if form is not None:
            data = urllib.parse.urlencode(form, doseq=True).encode()
            h["Content-Type"] = "application/x-www-form-urlencoded"
        if json_body is not None:
            data = json.dumps(json_body).encode()
            h["Content-Type"] = "application/json"
        try:
            r = opener.open(urllib.request.Request(self.base + path, data=data, headers=h, method=method), timeout=60)
        except urllib.error.HTTPError as e:
            r = e
        hd = {k.lower(): v for k, v in r.headers.items()}
        cookies = r.headers.get_all("Set-Cookie") or []
        for c in cookies:
            name, _, rest = c.partition("=")
            self.jar[name.strip()] = rest.split(";")[0]
        hd["set-cookie-names"] = sorted({c.partition("=")[0].strip() for c in cookies})
        res = (r.status, hd, r.read().decode("utf-8", "replace"))
        self.log.append((f"{method} {path}", res))
        return res

    def state(self):
        """The state param of the last response's Location."""
        loc = self.log[-1][1][1].get("location", "")
        return urllib.parse.parse_qs(urllib.parse.urlparse(loc).query).get("state", [""])[0]


def jwt_claims(tok):
    try:
        p = tok.split(".")[1]
        return json.loads(base64.urlsafe_b64decode(p + "=" * (-len(p) % 4)))
    except Exception:
        return "BAD"


def norm_location(loc):
    if not loc:
        return loc
    u = urllib.parse.urlparse(loc)
    q = []
    for k, v in urllib.parse.parse_qsl(u.query, keep_blank_values=True):
        if k == "nonce":
            v = "NONCE"
        elif k == "state":
            c = jwt_claims(v)
            if isinstance(c, dict):
                c["nonce"] = "NONCE"
            v = json.dumps(c, sort_keys=True)
        q.append((k, v))
    # the raw query string too, with the random values blanked, so escaping is compared
    raw = re.sub(r'(nonce=)[0-9a-f]{48}', r'\1N', u.query)
    raw = re.sub(r'(state=)[A-Za-z0-9_.-]+', r'\1S', raw)
    return u._replace(query=raw).geturl() + "  " + json.dumps(q)


def norm(b):
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'"(request_id|session_id|id)":"?[0-9a-f-]{20,}"?', r'"\1":"U"', b)
    return re.sub(r'\s+', ' ', b).strip()


def compare(name, a, b):
    probs = []
    if a[0] != b[0]:
        probs.append(f"status {a[0]} vs {b[0]}")
    # the shared API layer sets no session or CSRF cookie (Rails does)
    api = name.split(" ", 1)[-1].startswith("/api/")
    for h in HEADERS + ([] if api else ["set-cookie-names"]):
        va, vb = a[1].get(h), b[1].get(h)
        if h == "location":
            va, vb = norm_location(va), norm_location(vb)
        if va != vb:
            probs.append(f"{h}: {va!r} vs {vb!r}")
    x, y = norm(a[2]), norm(b[2])
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n      R: {x[max(0, i - 150):i + 250]}\n      S: {y[max(0, i - 150):i + 250]}")
    who = f" ({served_by(b[1])})" if served_by else ""
    return probs, who


s = seed()
flows = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    flows = [f for f in flows if re.search(os.environ["ONLY"], f[0])]
snap = snapshot_db()
ok = 0
for name, flow in flows:
    runs = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        restore_db(snap)
        sd = Side(base, s)
        flow(sd)
        runs[side] = (sd.log, dump_tables())
    probs = []
    served = []
    (la, ta), (lb, tb) = runs["rails"], runs["rust"]
    if len(la) != len(lb):
        probs.append(f"step count {len(la)} vs {len(lb)}")
    for (step, ra), (_, rb) in zip(la, lb):
        p, who = compare(step, ra, rb)
        served.append(f"{ra[0]}{who}")
        probs += [f"[{step}] {x}" for x in p]
    probs += full_diff(ta, tb)
    print(("SAME " if not probs else "DIFF ") + name + "  " + " ".join(served), flush=True)
    for p in probs:
        print("   " + p[:1500], flush=True)
    ok += not probs
print(f"{ok} of {len(flows)} identical")
sys.exit(0 if ok == len(flows) else 1)
