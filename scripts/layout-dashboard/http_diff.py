#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 7 layout-dashboard (widget/educator
dashboard layout flags).
Diffs Rails vs Rust on status, relevant headers, and normalized response body.
Includes unauthorized user checks for every ported route."""
import difflib, json, re, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
C = s["course"]

API_HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, method, path, who=None, session=False, accept="application/json", body=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if accept:
        h["Accept"] = accept
    if who:
        if session:
            h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym_id"])
        else:
            h["Authorization"] = "Bearer " + U[who]["token"]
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

def norm_html(raw):
    text = raw.decode("utf-8", "replace")
    # minijinja escapes "/" as &#x2f; (same text in a browser); blank
    # lines from ERB whitespace aren't content
    text = text.replace("&#x2f;", "/")
    text = re.sub(r"\s+", " ", text)
    text = re.sub(r">\s*<", ">\n<", text).strip()
    text = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', text)
    text = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content="<CSRF>"', text)
    text = re.sub(r'"nonce":"[^"]+"', '"nonce":"<NONCE>"', text)
    text = re.sub(r'nonce="[^"]+"', 'nonce="<NONCE>"', text)
    return text

def extract_env(html_text):
    m = re.search(r'ENV = (\{.*?\}); ', html_text, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host"):
        env.pop(k, None)
    return env

# (label, method, path, who, session, kind)
CASES = [(f"dashboard_{w}", "GET", "/", w, True, "html_env") for w in U]
CASES += [(f"course_{w}", "GET", f"/courses/{C}", w, True, "html_env") for w in U]
CASES += [("dashboard_anon", "GET", "/", None, True, "status")]
E, OE, UE = s["event"], s["other_event"], s["user_event"]
TID = U["teacher"]["id"]
for w in ("teacher", "admin", "opted_in", "done_teacher"):
    CASES += [(f"cal_new_{w}", "GET", f"/courses/{C}/calendar_events/new", w, True, "html_env"),
              (f"cal_edit_{w}", "GET", f"/courses/{C}/calendar_events/{E}/edit", w, True, "html_env")]
CASES += [("cal_new_title", "GET", f"/courses/{C}/calendar_events/new?title=Hi%3Cx%3E&start_at=2026-12-01", "teacher", True, "html_env"),
          ("cal_new_web_conf_empty", "GET", f"/courses/{C}/calendar_events/new?web_conference=", "teacher", True, "html_env"),
          ("cal_edit_web_conf_empty", "GET", f"/courses/{C}/calendar_events/{E}/edit?web_conference=", "teacher", True, "html_env"),
          ("cal_user_new_self", "GET", f"/users/{TID}/calendar_events/new", "teacher", True, "html_env"),
          ("cal_user_new_web_conf_empty", "GET", f"/users/{TID}/calendar_events/new?web_conference=&return_to=/calendar", "teacher", True, "html_env"),
          ("cal_user_edit_self", "GET", f"/users/{TID}/calendar_events/{UE}/edit", "teacher", True, "html_env"),
          ("cal_user_new_refused", "GET", f"/users/{TID}/calendar_events/new", "opted_in", True, "status"),
          ("cal_user_edit_refused", "GET", f"/users/{TID}/calendar_events/{UE}/edit", "opted_in", True, "status"),
          ("cal_user_new_anon", "GET", f"/users/{TID}/calendar_events/new", None, True, "status"),
          ("cal_new_return_to", "GET", f"/courses/{C}/calendar_events/new?return_to=/calendar", "teacher", True, "html_env"),
          ("cal_new_return_to_full", "GET", f"/courses/{C}/calendar_events/new?return_to=" + urllib.parse.quote("http://www.example.com/calendar#view_name=month&view_start=2026-12-01", safe=""), "teacher", True, "html_env"),
          ("cal_new_return_to_query", "GET", f"/courses/{C}/calendar_events/new?return_to=" + urllib.parse.quote("/calendar?include_contexts=course_1&x=%20y", safe=""), "teacher", True, "html_env"),
          ("cal_new_return_to_other_host", "GET", f"/courses/{C}/calendar_events/new?return_to=" + urllib.parse.quote("https://evil.example.org:8443/calendar2", safe=""), "teacher", True, "html_env"),
          ("cal_new_return_to_ignored", "GET", f"/courses/{C}/calendar_events/new?return_to=/courses", "teacher", True, "html_env"),
          ("cal_edit_return_to", "GET", f"/courses/{C}/calendar_events/{E}/edit?return_to=" + urllib.parse.quote("http://www.example.com/calendar#view_name=week", safe=""), "teacher", True, "html_env"),
          ("cal_new_return_to_student", "GET", f"/courses/{C}/calendar_events/new?return_to=/calendar", "opted_in", True, "html_env"),
          ("cal_edit_other_course", "GET", f"/courses/{C}/calendar_events/{OE}/edit", "admin", True, "html_env"),
          ("cal_new_anon", "GET", f"/courses/{C}/calendar_events/new", None, True, "status"),
          ("planner_feedback_text", "GET", "/api/v1/planner/items?start_date=2026-12-01&end_date=2026-12-20", "opted_in", False, "json"),
          ("planner_feedback_html", "GET", "/api/v1/planner/items?start_date=2026-12-01&end_date=2026-12-20&use_html_comment=true", "opted_in", False, "json"),
          ("planner_feedback_admin", "GET", "/api/v1/planner/items?start_date=2026-12-01&end_date=2026-12-20", "admin", False, "json"),
          ("planner_feedback_anon", "GET", "/api/v1/planner/items?start_date=2026-12-01&end_date=2026-12-20", None, False, "json")]
N = s["note"]
BODIES = {}
for label, method, path, body in [
    ("note_create_empty", "POST", "/api/v1/planner_notes", {}),
    ("note_create_no_title", "POST", "/api/v1/planner_notes", {"todo_date": "2026-12-09"}),
    ("note_create_blank_title", "POST", "/api/v1/planner_notes", {"title": "  ", "todo_date": "2026-12-09T10:00:00Z"}),
    ("note_create_no_date", "POST", "/api/v1/planner_notes", {"title": "x"}),
    ("note_create_bad_date", "POST", "/api/v1/planner_notes", {"title": "x", "todo_date": "garbage"}),
    ("note_update_js_date", "PUT", f"/api/v1/planner_notes/{N}", {"title": "JS Date Note", "todo_date": "Tue Dec 08 2026 23:59:00 GMT+0000 (Coordinated Universal Time)"}),
    ("note_create_course_refused", "POST", "/api/v1/planner_notes", {"title": "", "course_id": s["course"] + 1}),
    ("note_update_blank_title", "PUT", f"/api/v1/planner_notes/{N}", {"title": ""}),
    ("note_update_blank_date", "PUT", f"/api/v1/planner_notes/{N}", {"todo_date": ""}),
    ("note_update_both", "PUT", f"/api/v1/planner_notes/{N}", {"title": "", "todo_date": ""}),
]:
    CASES.append((label, method, path, "opted_in", False, "json"))
    BODIES[label] = body
CASES.append(("note_update_other_user", "PUT", f"/api/v1/planner_notes/{N}", "teacher", False, "json"))
BODIES["note_update_other_user"] = {"title": ""}
if __import__("os").environ.get("TOURS") == "1" or __import__("os").environ.get("TUTORIAL") == "1" or __import__("os").environ.get("CLASSIC") == "1":
    CASES = [c for c in CASES if c[0].startswith(("dashboard_", "course_"))]
if __import__("os").environ.get("ONLY_CAL"):
    CASES = [c for c in CASES if c[0].startswith(("cal_", "note_", "planner_"))]
if __import__("os").environ.get("RQD") == "1":
    CASES = [c for c in CASES if c[0].startswith("planner_")]

passed = 0
failed = 0
for label, method, path, who, sess, kind in CASES:
    accept = "text/html" if kind.startswith("html") or kind == "status" else "application/json"
    body = BODIES.get(label)
    ra = send(rails_url, method, path, who=who, session=sess, accept=accept, body=body)
    ru = send(rust_url, method, path, who=who, session=sess, accept=accept, body=body)
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if kind == "json":
        for h in API_HEADERS:
            if ra[1].get(h) != ru[1].get(h):
                errs.append(f"header {h}: rails={ra[1].get(h)!r} rust={ru[1].get(h)!r}")
        if ra[2] != ru[2]:
            try:
                ja, jb = json.loads(ra[2]), json.loads(ru[2])
                if ja != jb:
                    errs.append(f"json differs:\n  rails={json.dumps(ja)[:300]}\n  rust ={json.dumps(jb)[:300]}")
            except Exception as exc:
                errs.append(f"body differs ({exc}): rails={ra[2][:200]!r} rust={ru[2][:200]!r}")
    elif kind == "html_frag":
        if norm_html(ra[2]) != norm_html(ru[2]):
            errs.append(f"html frag differs:\n  rails={norm_html(ra[2])[:250]!r}\n  rust ={norm_html(ru[2])[:250]!r}")
    elif kind == "html_env":
        ea, eb = extract_env(norm_html(ra[2])), extract_env(norm_html(ru[2]))
        if ea is None or eb is None:
            errs.append(f"missing ENV: rails={ea is not None} rust={eb is not None}")
        elif ea != eb:
            diff_keys = [k for k in sorted(set(ea) | set(eb)) if ea.get(k) != eb.get(k)]
            errs.append(f"ENV keys differ: {diff_keys[:10]}")
            for k in diff_keys[:3]:
                errs.append(f"  ENV[{k}]: rails={str(ea.get(k))[:180]} | rust={str(eb.get(k))[:180]}")
        ha = re.sub(r'ENV = \{.*?\}; ', '', norm_html(ra[2]), flags=re.S).splitlines()
        hb = re.sub(r'ENV = \{.*?\}; ', '', norm_html(ru[2]), flags=re.S).splitlines()
        if ha != hb:
            d = [l for l in difflib.unified_diff(ha, hb, "rails", "rust", n=0, lineterm="")][:12]
            errs.append("html differs:\n    " + "\n    ".join(x[:200] for x in d))
    if errs:
        failed += 1
        print(f"FAIL {label} ({method} {path}):")
        for e in errs:
            print(f"  {e}")
    else:
        passed += 1
        print(f"PASS {label}")

print(f"\nTOTAL: {passed}/{passed + failed} identical")
sys.exit(0 if failed == 0 else 1)
