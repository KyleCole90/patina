#!/usr/bin/env python3
"""Gate 1 for w22 files: HTTP + full DB diff. Cases come from $CASES."""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import gate_db
try:
    from served import served_by
except Exception:
    served_by = None

RAILS, RUST, DB, SEED = sys.argv[1:5]
S = json.load(open(SEED))
REDIS_DB = str(int(re.search(r"(\d+)$", DB).group(1)) + 1)
NOW = "2026-05-04T12:00:00.000000Z"
HEADERS = ["content-type", "location", "cache-control", "pragma", "x-robots-tag", "www-authenticate"]
MASK = {"uuid", "request_context_id", "backtrace", "hostname", "pid", "request_id", "tag", "locked_by"}

c = S["course"]
t_id = S["teacher"]
J = {"accept": "application/json"}
JPOST = {**J, "content_type": "application/json"}
q = urllib.parse.urlencode
normalize_json = None
CASES_FILE = os.environ.get("CASES", "cases_b1.py")
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), CASES_FILE)).read())


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, case):
    name, method, path, who, extra = case
    hd = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(S["root"]),
        "Accept": extra.get("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    }
    hd.update(extra.get("headers", {}))
    if extra.get("test_host"):
        hd["X-Canvas-Test-Host"] = extra["test_host"]
    if extra.get("xhr"):
        hd["X-Requested-With"] = "XMLHttpRequest"
    if who:
        hd["X-Canvas-Test-Pseudonym"] = str(S[who + "_p"])
    data = extra.get("data", "").encode() if method in ("POST", "PUT", "PATCH") else None
    if data is not None:
        hd["Content-Type"] = extra.get("content_type", "application/x-www-form-urlencoded")
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, headers=hd, method=method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")


def norm_loc(v):
    if not v:
        return v
    return re.sub(r"(sf_verifier|token)=[^&]+", r"\1=JWT", v)


def norm_html(s):
    s = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', s)
    s = re.sub(r'"authenticity_token":"[^"]+"', '"authenticity_token":"CSRF"', s)
    s = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', s)
    s = re.sub(r'content="[^"]+" name="csrf-token"', 'content="CSRF" name="csrf-token"', s)
    s = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', s)
    s = re.sub(r'(csrf|nonce|request_id|session_id|page_view_id|REQUEST_ID)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r"\1 U", s)
    s = re.sub(r"\s+", " ", s).strip()
    return re.sub(r"</body> </html>$", "</body>", s)


def mask_uuid(v):
    # a new attachment's random uuid (the DB diff masks it too)
    if isinstance(v, dict):
        return {k: "M" if k == "uuid" else mask_uuid(x) for k, x in v.items()}
    if isinstance(v, list):
        return [mask_uuid(x) for x in v]
    return v


def compare(ra, rb):
    probs = []
    if ra[0] != rb[0]:
        probs.append(f"status {ra[0]} vs {rb[0]}")
    for h in HEADERS:
        va, vb = ra[1].get(h), rb[1].get(h)
        if h == "location":
            va, vb = norm_loc(va), norm_loc(vb)
        if va != vb:
            probs.append(f"{h}: {va!r} vs {vb!r}")
    ct = (ra[1].get("content-type") or "").lower()
    if "application/json" in ct:
        try:
            ja, jb = mask_uuid(json.loads(ra[2])), mask_uuid(json.loads(rb[2]))
            if normalize_json:
                ja, jb = normalize_json(ja), normalize_json(jb)
            if ja != jb:
                probs.append(f"json diff\n      R: {json.dumps(ja, sort_keys=True)[:500]}\n      S: {json.dumps(jb, sort_keys=True)[:500]}")
            return probs
        except (ValueError, TypeError):
            pass
    ba, bb = norm_html(ra[2]), norm_html(rb[2])
    if ba != bb:
        i = next((i for i in range(min(len(ba), len(bb))) if ba[i] != bb[i]), min(len(ba), len(bb)))
        probs.append(f"body @{i}\n      R: {ba[max(0, i-120):i+240]!r}\n      S: {bb[max(0, i-120):i+240]!r}")
    return probs


def masked(table, cols, lines):
    names = [x.strip().strip('"') for x in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    # The progression INSERT uses PostgreSQL now(), outside the frozen Rails clock.
    if table == "context_module_progressions":
        idx.append(names.index("created_at"))
    out = []
    for line in lines:
        if table == "error_reports":
            # The YAML copy of request_id also varies between Rails requests.
            line = re.sub(r"(request_id: )'?[0-9a-f-]{36}'?", r"\1M", line)
            line = re.sub(r"(hostname|pid): [^\\]*", r"\1: M", line)
            # The MIME type hash uses Ruby's per-process hash key.
            line = re.sub(r"hash: -?\d+", "hash: H", line)
        f = line.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        out.append("\t".join(f))
    return sorted(out)


def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        la, lb = masked(t, cols, ta.get(t, ("", []))[1]), masked(t, cols, tb.get(t, ("", []))[1])
        if la != lb:
            left, right = [x for x in la if x not in lb], [x for x in lb if x not in la]
            if len(left) == len(right) == 1:
                fields = []
                for name, a, b in zip(cols.split(","), left[0].split("\t"), right[0].split("\t")):
                    if a != b:
                        off = next((i for i, pair in enumerate(zip(a, b)) if pair[0] != pair[1]), min(len(a), len(b)))
                        span = slice(max(0, off - 50), off + 120)
                        fields.append(f"{name.strip()} @{off} {a[span]!r} vs {b[span]!r}")
                probs.append(f"table {t}: " + ", ".join(fields))
            else:
                probs.append(f"table {t}:\n      R: {left[:2]}\n      S: {right[:2]}")
    return probs


only = os.environ.get("ONLY")
cases = [x for x in CASES if not only or re.search(only, x[0])]
snap = gate_db.snapshot(DB)
# FILES_DIR (in the Rails container) is put back before each side, like the
# DB, so a case that moves a file on disk doesn't change the next side's run
files_dir = os.environ.get("FILES_DIR")
files_box = os.environ.get("FILES_BOX", f"canvas-test-server-{os.environ.get('SLOT', '')}")
if files_dir:
    subprocess.run(["docker", "exec", files_box, "sh", "-c", f"mkdir -p {files_dir} && rm -rf {files_dir}.gate && cp -a {files_dir} {files_dir}.gate"], check=True)
ok = 0
for case in cases:
    runs = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        gate_db.restore(DB, snap)
        if files_dir:
            subprocess.run(["docker", "exec", files_box, "sh", "-c", f"rm -rf {files_dir} && cp -a {files_dir}.gate {files_dir}"], check=True)
        subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", REDIS_DB, "FLUSHDB"], stdout=subprocess.DEVNULL, check=True)
        res = send(base, case)
        runs[side] = (res, gate_db.tables(gate_db.snapshot(DB)))
    ra, ta = runs["rails"]
    rb, tb = runs["rust"]
    probs = compare(ra, rb)
    probs += full_diff(ta, tb)
    who = served_by(rb[1]) if served_by else "?"
    if os.environ.get("REQUIRE_RUST") and who != "rust":
        probs.append(f"served by {who}")
    print(("SAME " if not probs else "DIFF ") + f"{case[0]}  {ra[0]} ({who})", flush=True)
    for p in probs:
        print("   " + p[:2000], flush=True)
    ok += not probs

print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
