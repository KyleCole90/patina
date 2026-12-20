#!/usr/bin/env python3
"""Replay recorded /api/v1 GETs against Rails and Rust and diff them byte-level.

    replay.py ROUTES.json [filter]

ROUTES.json comes from capture.py. Each GET template with at least MIN_HITS
recorded requests becomes a case: its :id segments and the ids in its most
common recorded query string are mapped onto the seed (seed.rb, ids_$SLOT.json),
and it is sent as each user in USERS (default teacher,student,admin).

Each server gets the whole sequence from the same restored snapshot (Rails
first, then Rust); the end-of-run DB rows are diffed too. Compared per
response: status, the normalized headers in HEADERS, and the body bytes. A
body diff is classified (key order, null vs missing, number format, date
format, value) at its first differing JSON path.

Env: SLOT (14), OUT (dir with ids_/seed_ files; results go to OUT/replay.jsonl),
MIN_HITS (10), QUERIES (2), USERS, ONLY (comma list of families), RAILS_ONLY=1.
"""
import collections
import datetime
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import gate_db  # noqa: E402

SLOT = os.environ.get("SLOT", "14")
OUT = os.environ.get("OUT", "/scratch/wave31/http-diff-api/out")
os.environ.setdefault("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{SLOT}")
from served import rust_served  # noqa: E402

S = json.load(open(os.path.join(OUT, f"ids_{SLOT}.json")))
NOW = "2026-12-12T12:00:00Z"
HOST = "www.example.com"
USERS = os.environ.get("USERS", "teacher,student,admin").split(",")
MIN_HITS = int(os.environ.get("MIN_HITS", "10"))
QUERIES = int(os.environ.get("QUERIES", "2"))  # most common recorded query strings per template
# headers a client reads; everything else (date, request ids, cost, runtime) varies per request
HEADERS = ["content-type", "link", "cache-control", "pragma", "etag", "last-modified", "vary", "location",
           "content-disposition", "x-total", "x-frame-options", "x-content-type-options", "x-xss-protection",
           "referrer-policy", "content-security-policy", "access-control-allow-origin", "x-canvas-meta",
           "x-download-options", "x-permitted-cross-domain-policies", "x-canvas-user-id", "x-canvas-real-user-id"]

# :id after this segment -> seed key ("ME" = the acting user)
SEG = {"courses": "course", "accounts": "account", "users": "ME", "assignments": "assignment",
       "submissions": "ME", "sections": "section", "folders": "folder", "files": "file", "modules": "module",
       "items": "module_item", "pages": "page", "discussion_topics": "topic", "quizzes": "quiz", "groups": "group",
       "group_categories": "group_category", "calendar_events": "calendar_event",
       "appointment_groups": "appointment_group", "progress": "progress", "planner_notes": "planner_note",
       "conversations": "conversation", "outcomes": "outcome", "outcome_groups": "outcome_group",
       "enrollments": "enrollment", "custom_gradebook_columns": "custom_column", "terms": "term",
       "grading_period_sets": "gps", "rubrics": "rubric", "announcements": "announcement",
       "assignment_groups": "assignment_group", "rollups": "ME", "students": "student", "graders": "teacher",
       "observees": "student", "observers": "observer", "content_shares": None}
QCTX = re.compile(r"\b(course|user|group|account|course_section)_(\d+)\b")
QKEY = {"student_ids": "student", "user_ids": "student", "user_id": "ME", "assignment_ids": "assignment",
        "assignment_id": "assignment", "course_id": "course", "section_ids": "section", "student_id": "student"}


def fill(tpl, user):
    segs, out = tpl.split("/"), []
    for i, s in enumerate(segs):
        if s != ":id":
            out.append(s)
            continue
        key = SEG.get(segs[i - 1])
        if key is None:
            return None
        out.append(str(S[user] if key == "ME" else S[key]))
    return "/".join(out)


def fill_query(q, user):
    pairs = urllib.parse.parse_qsl(q, keep_blank_values=True)
    out = []
    for k, v in pairs:
        base = k.split("[")[0]
        ctx = {"course": S["course"], "user": S[user], "group": S["group"], "account": S["account"],
               "course_section": S["section"]}
        v = QCTX.sub(lambda m: f"{m.group(1)}_{ctx[m.group(1)]}", v)
        if base in QKEY and v.isdigit():
            v = str(S[user] if QKEY[base] == "ME" else S[QKEY[base]])
        out.append((k, v))
    return urllib.parse.urlencode(out, safe="[]")


# hand-built cases no recorded template reaches: (family, template, users, url(user), accept)
EXTRA = [
    ("extra/visibility", "/api/v1/courses/:id/assignment_groups", ["admin", "teacher"],
     lambda u: f"/api/v1/courses/{S['course2']}/assignment_groups?include[]=assignments&include[]=assignment_visibility", None),
    # course_paces#load_context: @context is the Enrollment / CourseSection the param names
    ("extra/course_pacing", "/api/v1/courses/:id/course_pacing/new?enrollment_id=:id", ["teacher", "student"],
     lambda u: f"/api/v1/courses/{S['course']}/course_pacing/new?enrollment_id={S['enrollment']}", None),
    ("extra/course_pacing", "/api/v1/courses/:id/course_pacing/new?course_section_id=:id", ["teacher", "student"],
     lambda u: f"/api/v1/courses/{S['course']}/course_pacing/new?course_section_id={S['section2']}", None),
    ("extra/course_pacing", "/api/v1/courses/:id/course_pacing/new?enrollment_id=:id (paced)", ["teacher", "admin", "student"],
     lambda u: f"/api/v1/courses/{S['course2']}/course_pacing/new?enrollment_id={S['enrollment2']}", None),
    ("extra/course_pacing", "/api/v1/courses/:id/course_pacing/new?course_section_id=:id (paced)", ["teacher", "admin", "student"],
     lambda u: f"/api/v1/courses/{S['course2']}/course_pacing/new?course_section_id={S['section3']}", None),
    ("extra/course_pacing", "/courses/:id/course_pacing?course_section_id=:id (paced)", ["teacher", "student"],
     lambda u: f"/courses/{S['course2']}/course_pacing?course_section_id={S['section3']}", "text/html"),
    ("extra/course_pacing", "/courses/:id/course_pacing?enrollment_id=:id (paced)", ["teacher"],
     lambda u: f"/courses/{S['course2']}/course_pacing?enrollment_id={S['enrollment2']}", "text/html"),
    ("extra/course_pacing", "/courses/:id/course_pacing?course_section_id=:id", ["teacher"],
     lambda u: f"/courses/{S['course']}/course_pacing?course_section_id={S['section2']}", "text/html"),
    ("extra/course_pacing", "/courses/:id/course_pacing?enrollment_id=:id", ["teacher", "student"],
     lambda u: f"/courses/{S['course']}/course_pacing?enrollment_id={S['enrollment']}", "text/html"),
    ("extra/course_pacing", "/courses/:id/course_pacing?course_section_id=0", ["teacher"],
     lambda u: f"/courses/{S['course2']}/course_pacing?course_section_id=0", "text/html"),
    ("extra/course_pacing", "/api/v1/courses/:id/course_pacing/new?enrollment_id=0", ["teacher"],
     lambda u: f"/api/v1/courses/{S['course2']}/course_pacing/new?enrollment_id=0", None),
    # users#admin_merge: authorized_action refuses inside the action (page view logged)
    ("extra/admin_merge", "/users/:id/admin_merge", ["teacher", "student", "admin"],
     lambda u: f"/users/{S['student2']}/admin_merge", None),
    ("extra/admin_merge", "/users/:id/admin_merge (html)", ["teacher", "student", "admin"],
     lambda u: f"/users/{S['student2']}/admin_merge", "text/html"),
]


def cases(routes):
    only = set(filter(None, os.environ.get("ONLY", "").split(",")))
    for r in routes:
        if r["method"] != "GET" or r["hits"] < MIN_HITS or (only and r["family"] not in only):
            continue
        for q in (r["queries"] or [""])[:QUERIES]:
            for user in USERS:
                path = fill(r["template"], user)
                if path is None:
                    yield r, user, None
                    continue
                qs = fill_query(q, user)
                yield r, user, path + ("?" + qs if qs else "")
    for fam, tpl, users, url, accept in EXTRA:
        if only and fam not in only:
            continue
        for user in users:
            yield {"family": fam, "template": tpl, "accept": accept}, user, url(user)


def ip(n):
    r = subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", n],
                       capture_output=True, text=True)
    return r.stdout.split()[0] if r.returncode == 0 and r.stdout.split() else None


def send(base, user, url, accept=None):
    h = {"Host": HOST, "Accept": accept or "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(S["pseudonyms"][user])}
    req = urllib.request.Request(f"http://{base}:3000{url}", headers=h)

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k):
            return None
    try:
        with urllib.request.build_opener(NoRedirect).open(req, timeout=120) as r:
            return r.status, r.read(), r.headers
    except urllib.error.HTTPError as e:
        return e.code, e.read(), e.headers


# x-canvas-meta fields that measure the process (memory, cpu, db time, rate-limit bucket), not the request
META_VOLATILE = {"b", "m", "u", "y", "d", "rlr", "q"}


def norm_headers(h, base):
    out = {}
    for k in HEADERS:
        v = h.get_all(k)
        if v:
            v = ", ".join(v).replace(f"http://{base}:3000", "http://HOST").replace(f"http://{HOST}", "http://HOST")
            if k == "x-canvas-meta":
                v = ";".join(f"{f.split('=')[0]}=*" if f.split("=")[0] in META_VOLATILE else f
                             for f in v.strip(";").split(";"))
            out[k] = v
    cookies = sorted(c.split("=", 1)[0] for c in (h.get_all("set-cookie") or []))
    if cookies:
        out["set-cookie(names)"] = ",".join(cookies)
    return out


def first_diff(a, b, path="$"):
    """(kind, path, rails, rust) at the first JSON difference, or None."""
    if isinstance(a, dict) and isinstance(b, dict):
        if list(a) != list(b) and set(a) == set(b):
            return ("key order", path, list(a)[:12], list(b)[:12])
        for k in a:
            if k not in b:
                return ("null vs missing" if a[k] is None else "missing key", f"{path}.{k}", a[k], "<missing>")
        for k in b:
            if k not in a:
                return ("null vs missing" if b[k] is None else "extra key", f"{path}.{k}", "<missing>", b[k])
        for k in a:
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return None
    if isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            return ("list length", path, len(a), len(b))
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return None
    if a == b and type(a) is type(b):
        return None
    if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool) and a == b:
        return ("number format", path, a, b)
    if isinstance(a, str) and isinstance(b, str) and re.match(r"\d{4}-\d\d-\d\d", a) and re.match(r"\d{4}-\d\d-\d\d", b):
        return ("date format", path, a, b)
    return ("value", path, a, b)


def strip_guard(b):
    return b[len(b"while(1);"):] if b.startswith(b"while(1);") else b


def squash_html(b):
    return re.sub(rb"\s+", b" ", re.sub(rb">\s+<", b"><", b)).strip()


def classify(rb, ub):
    if rb == ub:
        return None
    try:
        a, b = json.loads(strip_guard(rb)), json.loads(strip_guard(ub))
    except Exception:
        if squash_html(rb) == squash_html(ub):
            return ("html whitespace", "$", len(rb), len(ub))
        return ("non-json body", "$", rb[:200].decode(errors="replace"), ub[:200].decode(errors="replace"))
    d = first_diff(a, b)
    if d:
        return d
    if rb.startswith(b"while(1);") != ub.startswith(b"while(1);"):
        return ("json guard", "$", rb[:12].decode(), ub[:12].decode())
    return ("serialization", "$", rb[:200].decode(errors="replace"), ub[:200].decode(errors="replace"))


# (template, diff kinds) that differ for a stated reason; listed, not counted as differ
# template -> (diff kinds a case may show, reason); a case is known when all
# its diff kinds are listed
KNOWN = {
    "/api/v1/planner/items": ({"header etag"},
        "Rails' ETag keys on a SecureRandom.uuid from Rails.cache (:null_store in test), new every request"),
    "/api/v1/users/:id/enrollments": ({"header cache-control", "header link", "status", "value",
                                       "header x-canvas-meta", "header content-security-policy"},
        "Rails raises PG::SyntaxError (state[]=current_future_and_restricted builds `AND (())`); Rust answers"),
    "/api/v1/courses/:id/quizzes/:id/submission_users": ({"serialization"},
        "QuizSubmissionUserSerializer's hash holds both :id and \"id\", so Rails' to_json writes \"id\" twice; "
        "the parsed JSON is the same"),
}
# template prefix -> (JSON paths of lists Rails builds without ORDER BY, reason).
# Such a list is compared as a set (sorted on both sides); any other diff,
# including a value inside the list, still counts.
# Rails replayed against itself (same snapshot, same request sequence)
# differs on both: the order is the query plan's, not the code's.
UNORDERED = {
    "/api/v1/audit/grade_change": ((("linked", "users"),),
        "Api::V1::GradeChangeEvent#linked_json loads User.where(id: ids) with no ORDER BY; Rust sends the same "
        "statement. Two Rails runs order linked.users differently (20 of 72 cases in a Rails-vs-Rails replay)"),
    "/api/v1/courses/:id/assignment_groups": ((("*", "assignments", "*", "assignment_visibility"),),
        "assignment_visibility is AssignmentVisibilityService's user ids, plucked with no ORDER BY; two Rails runs "
        "order it differently"),
}
SEED_TS = None
TS = re.compile(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?")


def mask(row):
    # wall-clock times after the seed that no request froze (X-Canvas-Test-Now is 2026-12-12)
    return TS.sub(lambda m: "<now>" if m.group(0)[:19] > SEED_TS and not m.group(0).startswith("2026-12-12")
                  else m.group(0), row)


def unordered_rule(template):
    return next((v for k, v in UNORDERED.items() if template.startswith(k)), None)


def sort_lists(v, path):
    if not path:
        return sorted(v, key=lambda x: json.dumps(x, sort_keys=True)) if isinstance(v, list) else v
    head, rest = path[0], path[1:]
    if head == "*" and isinstance(v, list):
        return [sort_lists(x, rest) for x in v]
    if isinstance(v, dict) and head in v:
        return {**v, head: sort_lists(v[head], rest)}
    return v


def as_sets(body, paths):
    try:
        v = json.loads(strip_guard(body))
    except Exception:
        return body
    for p in paths:
        v = sort_lists(v, p)
    return json.dumps(v).encode()


def run(base, plan):
    gate_db.restore(f"canvas_test_{SLOT}", open(os.path.join(OUT, f"seed_{SLOT}.sql")).read(), int(SLOT) + 1)
    res = [send(base, user, url, r.get("accept")) if url else None for r, user, url in plan]
    return res, gate_db.tables(gate_db.snapshot(f"canvas_test_{SLOT}"))


def main():
    global SEED_TS
    snap = os.path.join(OUT, f"seed_{SLOT}.sql")
    SEED_TS = datetime.datetime.fromtimestamp(os.path.getmtime(snap), datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")
    routes = json.load(open(sys.argv[1]))
    flt = sys.argv[2] if len(sys.argv) > 2 else ""
    plan = [c for c in cases(routes) if flt in c[0]["template"]]
    rails = ip(f"canvas-test-server-{SLOT}")
    rust = None if os.environ.get("RAILS_ONLY") else ip(f"canvas-rust-test-server-{SLOT}")
    rres, rdb = run(rails, plan)
    if not rust:
        for (r, user, url), x in zip(plan, rres):
            print(f"RAILS {user} {url}: {x and x[0]} {x and x[1][:200]}")
        return 0
    ures, udb = run(rust, plan)
    fams = collections.defaultdict(collections.Counter)
    out = open(os.path.join(OUT, "replay.jsonl"), "w")
    for (r, user, url), x, y in zip(plan, rres, ures):
        f = fams[r["family"]]
        if url is None:
            f["unmapped"] += 1
            continue
        rec = {"family": r["family"], "template": r["template"], "user": user, "url": url}
        diffs = []
        if x[0] != y[0]:
            diffs.append(("status", "", x[0], y[0]))
        hx, hy = norm_headers(x[2], rails), norm_headers(y[2], rust)
        for k in sorted(set(hx) | set(hy)):
            if hx.get(k) != hy.get(k):
                diffs.append((f"header {k}", "", hx.get(k), hy.get(k)))
        d = classify(x[1], y[1])
        rule = unordered_rule(r["template"])
        if d and rule:
            d = classify(as_sets(x[1], rule[0]), as_sets(y[1], rule[0]))
            if not d:
                rec["unordered"] = rule[1]
                diffs = [x for x in diffs if x[0] != "header etag"]
        if d:
            # Rack::ETag digests the body, so a body diff carries its own ETag diff
            diffs = [x for x in diffs if x[0] != "header etag"]
            diffs.append(d)
        kinds, reason = KNOWN.get(r["template"], (set(), None))
        known = bool(diffs) and {k for k, *_ in diffs} <= kinds and reason
        if known:
            rec["known"] = reason
        rec["status"] = [x[0], y[0]]
        rec["rust_served"] = bool(rust_served(y[2]))
        rec["diffs"] = diffs
        out.write(json.dumps(rec, default=str) + "\n")
        f["cases"] += 1
        f["identical" if not diffs and "unordered" not in rec else "unordered" if not diffs
          else "known" if known else "differ"] += 1
        if diffs and not known:
            print(f"DIFF {user:7s} {url} [{x[0]} vs {y[0]}]")
            for kind, p, a, b in diffs:
                print(f"   {kind} {p}: rails={str(a)[:160]!r} rust={str(b)[:160]!r}")
    dbd = []
    for t in sorted(set(rdb) | set(udb)):
        ra, ua = set(map(mask, rdb.get(t, ("", []))[1])), set(map(mask, udb.get(t, ("", []))[1]))
        if ra != ua:
            dbd.append(f"  table {t}: rails-only {sorted(ra - ua)[:2]} rust-only {sorted(ua - ra)[:2]}")
    print("\n| family | cases | identical | unordered | known | differ | unmapped |\n|---|---:|---:|---:|---:|---:|---:|")
    tot = collections.Counter()
    for fam, c in sorted(fams.items(), key=lambda kv: -kv[1]["cases"]):
        print(f"| {fam} | {c['cases']} | {c['identical']} | {c['unordered']} | {c['known']} | {c['differ']} | {c['unmapped']} |")
        tot.update(c)
    print(f"| total | {tot['cases']} | {tot['identical']} | {tot['unordered']} | {tot['known']} | {tot['differ']} | {tot['unmapped']} |")
    print("DB end state:", "same" if not dbd else "DIFFERS\n" + "\n".join(dbd))
    return 1 if tot["differ"] or dbd else 0


if __name__ == "__main__":
    sys.exit(main())
