#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for calendar_event create/update writes:
child_event_data, remove_child_events, series context_code moves, AG move refusal.
Runs against fresh DB seeds for Rails and Rust independently so write side effects
match identically."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url, seed_cmd = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
API_HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def reseed():
    out = subprocess.check_output(["bash", "-c", seed_cmd], text=True)
    for line in out.splitlines():
        if line.startswith("{"):
            return json.loads(line)
    raise RuntimeError(f"no json from seed: {out[:400]}")

def send(base, method, path, token=None, body=None):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + token
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body, doseq=True).encode("utf-8")
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def build_cases(s):
    U = s["users"]
    C = s["courses"]
    S = s["sections"]
    E = s["events"]
    t = U["teacher"]["token"]
    st = U["student"]["token"]
    c1 = f"course_{C['c1']}"
    c2 = f"course_{C['c2']}"
    cr = f"course_{C['c_refused']}"
    u_t = f"user_{U['teacher']['id']}"
    sec1 = f"course_section_{S['sec1']}"
    sec2 = f"course_section_{S['sec2']}"
    osec = f"course_section_{S['other_sec']}"
    return [
        # 1. Create with child_event_data (valid)
        ("create_with_child", "POST", "/api/v1/calendar_events", t, {
            "calendar_event[context_code]": c1,
            "calendar_event[title]": "New Sectioned",
            "calendar_event[child_event_data][0][context_code]": sec1,
            "calendar_event[child_event_data][0][start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-15T13:00:00Z",
        }),
        # 2. Create with child_event_data duplicate contexts -> 400
        ("create_dup_child_ctx", "POST", "/api/v1/calendar_events", t, {
            "calendar_event[context_code]": c1,
            "calendar_event[title]": "Dup",
            "calendar_event[child_event_data][0][context_code]": sec1,
            "calendar_event[child_event_data][0][start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-15T13:00:00Z",
            "calendar_event[child_event_data][1][context_code]": sec1,
            "calendar_event[child_event_data][1][start_at]": "2026-12-15T14:00:00Z",
            "calendar_event[child_event_data][1][end_at]": "2026-12-15T15:00:00Z",
        }),
        # 3. Create with child_event_data from wrong course -> 400
        ("create_wrong_course_sec", "POST", "/api/v1/calendar_events", t, {
            "calendar_event[context_code]": c1,
            "calendar_event[title]": "Wrong Sec",
            "calendar_event[child_event_data][0][context_code]": osec,
            "calendar_event[child_event_data][0][start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-15T13:00:00Z",
        }),
        # 4. Create with rrule + child_event_data -> 400
        ("create_rrule_with_child", "POST", "/api/v1/calendar_events", t, {
            "calendar_event[context_code]": c1,
            "calendar_event[title]": "Bad Rrule",
            "calendar_event[start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[end_at]": "2026-12-15T13:00:00Z",
            "calendar_event[rrule]": "FREQ=DAILY;INTERVAL=1;COUNT=2",
            "calendar_event[child_event_data][0][context_code]": sec1,
            "calendar_event[child_event_data][0][start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-15T13:00:00Z",
        }),
        # 5. Create with child_event_data refused student -> 401
        ("create_child_refused", "POST", "/api/v1/calendar_events", st, {
            "calendar_event[context_code]": c1,
            "calendar_event[title]": "Nope",
            "calendar_event[child_event_data][0][context_code]": sec1,
            "calendar_event[child_event_data][0][start_at]": "2026-12-15T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-15T13:00:00Z",
        }),
        # 6. Update child_event_data (update existing + add second section)
        ("update_child_data", "PUT", f"/api/v1/calendar_events/{E['ev_with_child']}", t, {
            "calendar_event[title]": "Updated Sectioned",
            "calendar_event[child_event_data][0][context_code]": sec1,
            "calendar_event[child_event_data][0][start_at]": "2026-12-10T14:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-10T15:00:00Z",
            "calendar_event[child_event_data][1][context_code]": sec2,
            "calendar_event[child_event_data][1][start_at]": "2026-12-10T16:00:00Z",
            "calendar_event[child_event_data][1][end_at]": "2026-12-10T17:00:00Z",
        }),
        # 7. Update remove_child_events=1 on event with children
        ("update_remove_children", "PUT", f"/api/v1/calendar_events/{E['ev_with_child2']}", t, {
            "calendar_event[title]": "Children Removed",
            "calendar_event[remove_child_events]": "1",
        }),
        # 8. Update remove_child_events=1 on plain event (More Options form)
        ("update_plain_remove_child_flag", "PUT", f"/api/v1/calendar_events/{E['ev_plain']}", t, {
            "calendar_event[title]": "Plain Edited",
            "calendar_event[remove_child_events]": "1",
        }),
        # 9. Update AG event moving context_code -> 400
        ("update_ag_move_refused", "PUT", f"/api/v1/calendar_events/{E['ag_appt']}", t, {
            "calendar_event[context_code]": u_t,
        }),
        # 10. Series update with same context_code (which=all)
        ("series_same_ctx_all", "PUT", f"/api/v1/calendar_events/{E['s_same'][0]}", t, {
            "calendar_event[title]": "Series Same Edited",
            "calendar_event[context_code]": c1,
            "which": "all",
        }),
        # 11. Series update moving context_code (which=one)
        ("series_move_one", "PUT", f"/api/v1/calendar_events/{E['s_move_one'][0]}", t, {
            "calendar_event[title]": "Moved One",
            "calendar_event[context_code]": c2,
            "which": "one",
        }),
        # 12. Series update moving context_code (which=all)
        ("series_move_all", "PUT", f"/api/v1/calendar_events/{E['s_move_all'][0]}", t, {
            "calendar_event[title]": "Moved All",
            "calendar_event[context_code]": c2,
            "which": "all",
        }),
        # 13. Series update moving context_code (which=following, with time change -> split)
        ("series_move_following", "PUT", f"/api/v1/calendar_events/{E['s_move_foll'][1]}", t, {
            "calendar_event[title]": "Moved Following",
            "calendar_event[context_code]": c2,
            "calendar_event[start_at]": "2026-12-11T16:00:00Z",
            "calendar_event[end_at]": "2026-12-11T17:00:00Z",
            "which": "following",
        }),
        # 14. Series update with remove_child_events=1 (More Options form)
        ("series_remove_child_flag", "PUT", f"/api/v1/calendar_events/{E['s_rm_child'][1]}", t, {
            "calendar_event[title]": "Series More Options",
            "calendar_event[remove_child_events]": "1",
            "which": "following",
        }),
        # 15. Series move to unauthorized destination context -> 401
        ("series_move_refused_dest", "PUT", f"/api/v1/calendar_events/{E['s_same'][0]}", t, {
            "calendar_event[context_code]": cr,
            "which": "all",
        }),
        # 16. Series update as refused student -> 401
        ("series_update_refused_student", "PUT", f"/api/v1/calendar_events/{E['s_same'][0]}", st, {
            "calendar_event[title]": "Hacked",
            "calendar_event[context_code]": c1,
            "which": "all",
        }),
    ]

def norm_val(v, id_map):
    if isinstance(v, list):
        return [norm_val(x, id_map) for x in v]
    if isinstance(v, dict):
        out = {}
        for k, val in v.items():
            if k in ("id", "parent_event_id") and isinstance(val, int):
                out[k] = id_map.setdefault(val, f"<ID_{len(id_map)}>")
            elif k in ("created_at", "updated_at"):
                out[k] = "<TS>"
            elif k == "series_uuid" and isinstance(val, str):
                out[k] = "<UUID>" if not val.startswith("11111111-") else val
            elif k in ("url", "html_url") and isinstance(val, str):
                out[k] = re.sub(r"(calendar_events/|event_id=|event=)\d+", r"\1<ID>", val)
                out[k] = re.sub(r"(courses|users|sections)/\d+", r"\1/<CTX>", out[k])
                out[k] = re.sub(r"(include_contexts=[a-z_]+_)\d+", r"\1<ID>", out[k])
            elif k in ("context_code", "effective_context_code") and isinstance(val, str):
                out[k] = re.sub(r"_\d+", "_<ID>", val)
            elif k == "all_context_codes" and isinstance(val, str):
                out[k] = re.sub(r"_\d+", "_<ID>", val)
            else:
                out[k] = norm_val(val, id_map)
        return out
    return v

def run_suite(base):
    s = reseed()
    cases = build_cases(s)
    results = {}
    for label, method, path, tok, body in cases:
        results[label] = send(base, method, path, token=tok, body=body)
    return [c[0] for c in cases], results

labels, rails_res = run_suite(rails_url)
_, rust_res = run_suite(rust_url)

passed = 0
failed = 0
for label in labels:
    ra = rails_res[label]
    ru = rust_res[label]
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    for h in API_HEADERS:
        if ra[1].get(h) != ru[1].get(h):
            errs.append(f"header {h}: rails={ra[1].get(h)!r} rust={ru[1].get(h)!r}")
    try:
        ja = norm_val(json.loads(ra[2]), {})
        jb = norm_val(json.loads(ru[2]), {})
        if ja != jb:
            errs.append(f"json differs:\n  rails={json.dumps(ja, sort_keys=True)[:500]}\n  rust ={json.dumps(jb, sort_keys=True)[:500]}")
    except Exception as exc:
        if ra[2] != ru[2]:
            errs.append(f"body differs ({exc}): rails={ra[2][:200]!r} rust={ru[2][:200]!r}")
    if errs:
        failed += 1
        print(f"FAIL {label}:")
        for e in errs:
            print(f"  {e}")
    else:
        passed += 1
        print(f"PASS {label}")

print(f"\nTOTAL: {passed}/{passed + failed} identical")
sys.exit(0 if failed == 0 else 1)
