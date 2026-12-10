#!/usr/bin/env python3
"""Gate 1 for w21 Commit 3 (routes/migrations): HTTP + full public DB diff."""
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

c, asg = S["course"], S["asg"]
sent, recv = S["sent_share"], S["recv_share"]
cc_mig, ov_mig = S["cc_mig"], S["ov_mig"]
t_id, s1, s2, oth, oth_sis = S["teacher"], S["student"], S["student2"], S["other"], S["other_sis"]
J = {"accept": "application/json"}
JPOST = {**J, "content_type": "application/json"}

CASES = [
    # content_shares#add_users (unregistered route -> now ported!)
    ("add_users new user", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": [oth]})}),
    ("add_users dedup + multi", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": [s1, s2, oth]})}),
    ("add_users sis_user_id", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": [f"sis_user_id:{oth_sis}"]})}),
    ("add_users missing receiver_ids", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", "teacher", {**JPOST, "data": "{}"}),
    ("add_users invalid receiver_ids", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": ["999999999", "bogus"]})}),
    ("add_users on received share (not owned)", "POST", f"/api/v1/users/self/content_shares/{recv}/add_users", "student", {**JPOST, "data": json.dumps({"receiver_ids": [oth]})}),
    ("add_users other user path 403", "POST", f"/api/v1/users/{t_id}/content_shares/{sent}/add_users", "student", {**JPOST, "data": json.dumps({"receiver_ids": [oth]})}),
    ("add_users anon 401", "POST", f"/api/v1/users/self/content_shares/{sent}/add_users", None, {**JPOST, "data": json.dumps({"receiver_ids": [oth]})}),

    # content_shares fallbacks eliminated (nickname, multi-receivers, missing/bad params, read_state non-string, self logged-out)
    ("shares sent nickname", "GET", "/api/v1/users/self/content_shares/sent", "teacher", J),
    ("shares sent anon self 401", "GET", "/api/v1/users/self/content_shares/sent", None, J),
    ("shares create multi + nickname", "POST", "/api/v1/users/self/content_shares", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": [s1, s2], "content_type": "assignment", "content_id": asg})}),
    ("shares create missing receiver_ids", "POST", "/api/v1/users/self/content_shares", "teacher", {**JPOST, "data": json.dumps({"content_type": "assignment", "content_id": asg})}),
    ("shares create non-numeric content_id", "POST", "/api/v1/users/self/content_shares", "teacher", {**JPOST, "data": json.dumps({"receiver_ids": [s1], "content_type": "assignment", "content_id": "abc"})}),
    ("shares update read_state int", "PUT", f"/api/v1/users/self/content_shares/{recv}", "student", {**JPOST, "data": json.dumps({"read_state": 123})}),
    ("shares update read_state array", "PUT", f"/api/v1/users/self/content_shares/{recv}", "student", {**JPOST, "data": json.dumps({"read_state": ["read"]})}),

    # exports_page & user_exports_page (with exports + running + expired)
    ("exports page course teacher", "GET", f"/courses/{c}/content_exports", "teacher2", {}),
    ("exports page course student 401", "GET", f"/courses/{c}/content_exports", "student", {}),
    ("exports page user student", "GET", "/dashboard/data_exports", "student", {}),

    # content_migrations selective_data (submodules, bad outcome group id, blank/nil qbank title, attachments)
    ("selective_data cc submodules", "GET", f"/api/v1/courses/{c}/content_migrations/{cc_mig}/selective_data?type=submodules_x", "teacher", J),
    ("selective_data cc bad outcome group", "GET", f"/api/v1/courses/{c}/content_migrations/{cc_mig}/selective_data?type=learning_outcome_groups_abc", "teacher", J),
    ("selective_data ov blank qbank", "GET", f"/api/v1/courses/{c}/content_migrations/{ov_mig}/selective_data?type=assessment_question_banks", "teacher", J),
    ("selective_data ov attachments", "GET", f"/api/v1/courses/{c}/content_migrations/{ov_mig}/selective_data?type=attachments", "teacher", J),
    ("selective_data other 401", "GET", f"/api/v1/courses/{c}/content_migrations/{ov_mig}/selective_data?type=attachments", "other", J),
    ("selective_data anon 401", "GET", f"/api/v1/courses/{c}/content_migrations/{ov_mig}/selective_data?type=attachments", None, J),

    # import_page tied folders
    ("import page tied folders teacher", "GET", f"/courses/{c}/content_migrations", "teacher2", {}),
]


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


def norm(b):
    if b is None:
        return None
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|REQUEST_ID)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r"\1 U", b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    return re.sub(r"\s+", " ", b).strip()


def masked(cols, lines):
    names = [x.strip().strip('"') for x in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    out = []
    for line in lines:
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
        la, lb = masked(cols, ta.get(t, ("", []))[1]), masked(cols, tb.get(t, ("", []))[1])
        if la != lb:
            probs.append(f"table {t}:\n      R: {[x for x in la if x not in lb][:2]}\n      S: {[x for x in lb if x not in la][:2]}")
    return probs


def main():
    only = os.environ.get("ONLY")
    cases = [x for x in CASES if not only or re.search(only, x[0])]
    snap = gate_db.snapshot(DB)
    ok = 0
    for case in cases:
        runs = []
        for base in (RAILS, RUST):
            gate_db.restore(DB, snap, REDIS_DB)
            res = send(base, case)
            runs.append((res, gate_db.tables(gate_db.snapshot(DB))))
        (a, ta), (b, tb) = runs
        probs = []
        if a[0] != b[0]:
            probs.append(f"status {a[0]} vs {b[0]}")
        for k in HEADERS:
            if norm(a[1].get(k)) != norm(b[1].get(k)):
                probs.append(f"{k}: {a[1].get(k)!r} vs {b[1].get(k)!r}")
        x, y = norm(a[2]), norm(b[2])
        if x != y:
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            probs.append(f"body\n      R: {x[max(0, i - 200):i + 300]}\n      S: {y[max(0, i - 200):i + 300]}")
        probs += full_diff(ta, tb)
        who = f" ({served_by(b[1])})" if served_by else ""
        print(("SAME " if not probs else "DIFF ") + case[0] + f" [{a[0]}]{who}", flush=True)
        for p in probs:
            print("   " + p[:2500], flush=True)
        ok += not probs
    gate_db.restore(DB, snap, REDIS_DB)
    print(f"{ok} of {len(cases)} identical")
    if ok != len(cases):
        sys.exit(1)


main()
