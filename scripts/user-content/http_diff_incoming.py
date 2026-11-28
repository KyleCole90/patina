#!/usr/bin/env python3
"""process_incoming_html_content parity: create the same record through Rails
and through Rust and compare what each stored (as the API returns it). Ids,
timestamps and urls differ between the two records, so only the HTML field,
the status and the field set are compared."""

import json
import sys
import urllib.error
import urllib.parse
import urllib.request


def req(base, method, path, who, form):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(who),
         "Content-Type": "application/x-www-form-urlencoded"}
    data = urllib.parse.urlencode(form).encode() if method != "GET" else None
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(r, timeout=60) as resp:
            status, raw = resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read().decode()
    try:
        return status, json.loads(raw.removeprefix("while(1);"))
    except ValueError:
        return status, raw


def main():
    rails, rust, setup = sys.argv[1:4]
    s = json.load(open(setup))
    cid, a1, gid = s["course_id"], s["att_id"], s["group_att_id"]
    teacher = s["users"]["teacher"]
    host = "http://www.example.com"
    bodies = {
        "verifier": f'<img src="/courses/{cid}/files/{a1}/download?verifier=abc&amp;wrap=1">',
        "contextless": f'<a href="/files/{a1}/download">f</a>',
        "absolute host": f'<a href="{host}/courses/{cid}/files/{a1}/preview?verifier=x">p</a><a href="{host}/about#x">h</a>',
        "other host": f'<a href="http://other.example.org/files/{a1}/download?verifier=x">o</a>',
        "user file": f'<a href="/users/{s["teacher_id"]}/files/{s["user_att_id"]}/download?verifier=v">u</a>',
        "group file": f'<a href="/files/{gid}/download?wrap=1&verifier=z">g</a>',
        "missing file": '<a href="/files/999999999/download?verifier=q">m</a>',
        "plain": "<p>no links</p>",
    }
    cases = []
    for name, html in bodies.items():
        cases.append((f"topic {name}", "POST", f"/api/v1/courses/{cid}/discussion_topics",
                      {"title": name, "message": html, "published": "false"}, "message"))
        cases.append((f"page {name}", "POST", f"/api/v1/courses/{cid}/pages",
                      {"wiki_page[title]": f"{name} page", "wiki_page[body]": html}, "body"))
        cases.append((f"event {name}", "POST", "/api/v1/calendar_events",
                      {"calendar_event[context_code]": f"course_{cid}", "calendar_event[title]": name,
                       "calendar_event[description]": html,
                       "calendar_event[start_at]": "2026-12-01T10:00:00Z"}, "description"))
    admin = s["users"]["admin"]
    gid_ = s["group_id"]
    for name, html in bodies.items():
        cases.append((f"preview course {name}", "POST", f"/api/v1/courses/{cid}/preview_html", {"html": html}, "html"))
        cases.append((f"preview group {name}", "POST", f"/api/v1/groups/{gid_}/preview_html", {"html": html}, "html"))
        cases.append((f"assignment {name}", "POST", f"/api/v1/courses/{cid}/assignments",
                      {"assignment[name]": name, "assignment[description]": html}, "description"))
        cases.append((f"notification {name}", "POST", f"/api/v1/accounts/{s['root_id']}/account_notifications",
                      {"account_notification[subject]": name, "account_notification[message]": html,
                       "account_notification[start_at]": "2026-11-01T00:00:00Z",
                       "account_notification[end_at]": "2027-01-01T00:00:00Z"}, "message", admin))
    cases.append(("quiz question show", "GET", f"/api/v1/courses/{cid}/quizzes/{s['quiz_id']}/questions/{s['qq_id']}", {}, "question_text"))
    cases.append(("quiz question answers", "GET", f"/api/v1/courses/{cid}/quizzes/{s['quiz_id']}/questions/{s['qq_id']}", {}, "answers"))
    cases.append(("preview refused", "POST", f"/api/v1/courses/{cid}/preview_html", {"html": "<b>x</b>"}, "html", s["users"]["outsider"]))
    ok = 0
    for case in cases:
        label, method, path, form, field = case[:5]
        who = case[5] if len(case) > 5 else teacher
        sa, ba = req(rails, method, path, who, form)
        sb, bb = req(rust, method, path, who, form)
        fa = ba.get(field) if isinstance(ba, dict) else ba
        fb = bb.get(field) if isinstance(bb, dict) else bb
        ka = sorted(ba) if isinstance(ba, dict) else None
        kb = sorted(bb) if isinstance(bb, dict) else None
        if (sa, fa, ka) == (sb, fb, kb):
            ok += 1
            print(f"PASS {label} ({sa})")
        else:
            print(f"FAIL {label} rails={sa} rust={sb}\n rails={fa!r}\n rust ={fb!r}")
            if ka != kb:
                print(f" keys differ: {set(ka or []) ^ set(kb or [])}")
    print(f"{ok}/{len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


main()
