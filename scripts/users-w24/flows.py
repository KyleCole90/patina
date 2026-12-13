#!/usr/bin/env python3
"""Gate 1 driver for users and profile: multi-step flows (a cookie jar per side).
Usage: flows.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Each flow runs on a restored snapshot of the seeded DB, once per side, and
compares every step's status, headers and body, plus the full DB diff.
Random values (nonces, the state JWT's nonce claim, error report request
ids, hostnames, pids) are masked; everything else must match."""
import base64, http.cookies, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import gate_db
import cases as C
from served import served_by

caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
NOW = os.environ.get("TEST_NOW", "2026-12-05T12:00:00.000000Z")
HEADERS = ["content-type", "location", "cache-control", "pragma", "content-disposition", "www-authenticate"]


def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=None)
    return json.loads([l for l in out.splitlines() if l.startswith("{")][-1])


def _redis_db():
    m = re.search(r'(\d+)$', DB)
    return str(int(m.group(1)) + 1)


def snapshot_db():
    return gate_db.snapshot(DB)


def restore_db(snap):
    gate_db.restore(DB, snap, _redis_db())


def dump_tables(raw=None):
    """Every table's rows after a write, by table."""
    return gate_db.tables(raw if raw is not None else snapshot_db())


MASK = {"backtrace", "uuid", "request_context_id", "crypted_password", "password_salt", "persistence_token",
        "single_access_token", "perishable_token", "lti_id", "lti_guid", "confirmation_code",
        "request_id", "token_salt", "crypted_token"}


# `find_or_create_progression` inserts with a literal 'NOW()': the wall clock
TABLE_MASK = {"context_module_progressions": {"created_at", "updated_at"}}


def masked(cols, lines, table=""):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK or n in TABLE_MASK.get(table, ())]
    if table.startswith("auditor_pseudonym_records_") and "hostname" in names:
        idx.append(names.index("hostname"))
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        # UserMerge#into updates login positions with the database clock,
        # outside the frozen Rails clock. Require a current timestamp.
        if table == "pseudonyms" and name.startswith(("merge into ", "combine ", "split ")):
            i = names.index("updated_at")
            if f[i].startswith(time.strftime("%Y-%m-%d ", time.gmtime())):
                f[i] = "DB NOW"
        if "data" in names:
            i = names.index("data")
            if i < len(f):
                f[i] = re.sub(r'(hostname|pid|request_id|session_id|REMOTE_ADDR|hash): [^\\]*', r'\1: M', f[i])
        out.append("\t".join(f))
    return sorted(out)


LIM = 100 if os.environ.get("DUMP") else 3


def registration_links(db):
    """Match a random registration URL only to the code saved on its channel."""
    def rows(table):
        cols, lines = db.get(table, ("", []))
        names = [c.strip().strip('"') for c in cols.split(",")]
        for line in lines:
            yield dict(zip(names, line.split("\t"))), line

    codes = {c["id"]: c["confirmation_code"] for c, _ in rows("communication_channels")}
    for table in db:
        if not table.startswith("messages_"):
            continue
        normalized = []
        for msg, line in rows(table):
            code = codes.get(msg.get("communication_channel_id"), "")
            if re.fullmatch(r"[a-zA-Z0-9_-]{4}|[a-zA-Z0-9_-]{25}", code):
                line = line.replace("/register/" + code, f"/register/CODE{len(code)}")
            normalized.append(line)
        db[table] = (db[table][0], normalized)


def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        la, lb = masked(cols, ta.get(t, ("", []))[1], t), masked(cols, tb.get(t, ("", []))[1], t)
        if la != lb:
            probs.append(f"table {t}:\n      R: {[l for l in la if l not in lb][:LIM]}\n      S: {[l for l in lb if l not in la][:LIM]}")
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
             "X-Canvas-Test-Reset": "1",
             "X-Canvas-Test-Domain-Root-Account": str(self.s["root"]), "Accept": accept, "User-Agent": "users-w24-gate1"}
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
    b = re.sub(r'"uuid":"[A-Za-z0-9_-]{20,}"', '"uuid":"UUID"', b)
    b = re.sub(r'"user_token":"(\d+)_[0-9a-f]{64}"', r'"user_token":"\1_T"', b)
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
    if (a[1].get("content-type") or "").startswith("application/json") and (b[1].get("content-type") or "").startswith("application/json"):
        try:
            x = json.dumps(json.loads(x), sort_keys=True, separators=(",", ":"))
            y = json.dumps(json.loads(y), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n      R: {x[max(0, i - 150):i + 250]}\n      S: {y[max(0, i - 150):i + 250]}")
    who = f" ({served_by(b[1])})"
    return probs, who


s = seed()
flows = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    flows = [f for f in flows if re.search(os.environ["ONLY"], f[0])]
snap = snapshot_db()
ok = 0
for name, flow in flows:
    runs = {}
    probs = []
    sides = (("rails", RAILS), ("rust", RUST))
    for side, base in sides * int(os.environ.get("REPEAT", "1")):
        restore_db(snap)
        sd = Side(base, s)
        flow(sd)
        db = dump_tables()
        registration_links(db)
        if caseset == "linked" and name.startswith("observe credentials "):
            # The random digest and salt cannot be compared literally. Only
            # a successful verification upgrades the legacy login to scrypt.
            cols, rows = db["pseudonyms"]
            fields = [c.strip().strip('"') for c in cols.split(",")]
            login = next(row.split("\t") for row in rows if row.split("\t")[fields.index("id")] == str(s["s1_p"]))
            upgraded = login[fields.index("crypted_password")].startswith("4000$8$1$")
            if upgraded != (sd.log[-1][1][0] == 200):
                probs.append(f"{side} wrong password migration outcome")
        if name == "calendar no uuid s2":
            # User#uuid lazily generates and persists the calendar identifier.
            cols, rows = db["users"]
            fields = [c.strip().strip('"') for c in cols.split(",")]
            row = next(r.split("\t") for r in rows if r.split("\t")[fields.index("id")] == str(s["s2"]))
            uuid = row[fields.index("uuid")]
            step, (status, headers, body) = sd.log[-1]
            if not re.fullmatch(r"[a-zA-Z0-9]{40}", uuid) or f"user_{uuid}.ics" not in body:
                probs.append(f"{side} calendar URL does not contain the persisted UUID")
            else:
                sd.log[-1] = (step, (status, headers, body.replace(uuid, "UUID")))
        if side in runs:
            first, first_db = runs[side]
            if len(sd.log) != len(first):
                probs.append(f"{side} repeated step count differs")
            for (step, ra), (_, rb) in zip(first, sd.log):
                differences, _ = compare(step, ra, rb)
                probs.extend(f"{side} repeated [{step}] {diff}" for diff in differences)
            probs.extend(f"{side} repeated {diff}" for diff in full_diff(first_db, db))
        else:
            runs[side] = (sd.log, db)
        if os.environ.get("DUMP"):
            d = os.path.join(os.environ["DUMP"], re.sub(r'\W+', '_', name))
            os.makedirs(d, exist_ok=True)
            for i, (step, res) in enumerate(sd.log):
                open(f"{d}/{i}-{side}.html", "w").write(f"{step}\n{res[0]} {json.dumps(res[1])}\n\n{res[2]}")
    served = []
    (la, ta), (lb, tb) = runs["rails"], runs["rust"]
    if len(la) != len(lb):
        probs.append(f"step count {len(la)} vs {len(lb)}")
    for (step, ra), (_, rb) in zip(la, lb):
        p, who = compare(step, ra, rb)
        served.append(f"{ra[0]}{who}")
        if served_by(rb[1]) != "rust":
            probs.append(f"[{step}] Rust server did not handle the request")
        probs += [f"[{step}] {x}" for x in p]
    probs += full_diff(ta, tb)
    print(("SAME " if not probs else "DIFF ") + name + "  " + " ".join(served), flush=True)
    for p in probs:
        print("   " + (p if os.environ.get("DUMP") else p[:1500]), flush=True)
    ok += not probs
print(f"{ok} of {len(flows)} identical")
sys.exit(0 if ok == len(flows) else 1)
