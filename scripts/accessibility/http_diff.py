#!/usr/bin/env python3
"""Sends the accessibility checker's JSON reads, in the shapes the check suite
sends them, to the Rails and Rust test servers and reports every difference
in status, body, and the headers the frontend reads.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON  (SETUP_JSON from http_setup.rb)"""
import json, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma"]
ACCEPT = "application/json+canvas-string-ids, application/json"

def get(base, path, who, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Accept-Language": "en-US,en;q=0.9", "X-Requested-With": "XMLHttpRequest"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    h.update(extra or {})
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

summary = ["filters=", "search=Searchable&filters=", "search=Nonexistent&filters=",
           "filters%5BartifactTypes%5D%5B%5D=wiki_page", "filters%5BartifactTypes%5D%5B%5D=assignment",
           "filters%5BartifactTypes%5D%5B%5D=discussion_topic&filters%5BartifactTypes%5D%5B%5D=announcement",
           "filters%5BartifactTypes%5D%5B%5D=bogus", "filters%5BruleTypes%5D%5B%5D=img-alt",
           "search=50%25+off_&filters=", "search=%5C&filters=", "search=+searchable+&filters=", ""]
scans = ["page=1&per_page=10&sort=issue_count&direction=desc&filters=",
         "page=2&per_page=10&sort=issue_count&direction=desc&filters=",
         "page=3&per_page=10&sort=issue_count&direction=desc&filters=",
         "page=1&per_page=10&sort=issue_count&direction=desc&search=Searchable&filters=",
         "page=1&per_page=10&sort=issue_count&direction=desc&search=Nonexistent&filters=",
         "page=1&per_page=10&sort=resource_name&direction=asc&filters=",
         "page=1&per_page=10&sort=issue_count&direction=asc&filters=",
         "page=1&per_page=10&sort=issue_count&direction=desc&filters%5BartifactTypes%5D%5B%5D=wiki_page",
         "page=1&per_page=50&sort=resource_type&direction=desc&filters=",
         "page=1&per_page=50&sort=resource_workflow_state&filters=",
         "page=1&per_page=50&sort=resource_updated_at&direction=DESC",
         "page=1&per_page=50&sort=bogus&filters%5BruleTypes%5D%5B%5D=img-alt&filters%5BruleTypes%5D%5B%5D=table-header",
         "per_page=5", "", "page=0", "page=99", "page=abc"]
cases = []
for who in ["teacher", "admin", "student", None]:
    for c in ["scanned", "empty", "off"]:
        base = f"/courses/{s[c]}/accessibility"
        cases.append((who, f"{base}/course_scan"))
        cases += [(who, f"{base}/issue_summary?{q}") for q in summary]
        cases += [(who, f"{base}/resource_scan?{q}") for q in scans]
cases += [("teacher", "/courses/999999/accessibility/course_scan"),
          ("teacher", "/courses/abc/accessibility/issue_summary")]
# account summary (AccountsController#accessibility_issue_summary) and page
for who in ["teacher", "admin", "student", None]:
    for a in [s["root"], s["sub"], "self", 999999, "abc"]:
        cases.append((who, f"/api/v1/accounts/{a}/accessibility_issue_summary"))
    cases += [(who, f"/api/v1/accounts/{s['root']}/accessibility_issue_summary?enrollment_term_id={s['term']}"),
              (who, f"/api/v1/accounts/{s['sub']}/accessibility_issue_summary.json?enrollment_term_id=999999")]
html_cases = [(who, f"/accounts/{a}/accessibility") for who in ["admin", "teacher", "student"]
              for a in [s["root"], s["sub"]]]

diffs = same = rust_served = 0
for who, path in cases:
    for extra in [None, {"Accept": ACCEPT}]:
        a, b = get(rails, path, who, extra), get(rust, path, who, extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails {a[0]} rust {b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if ja != jb:
            problems.append(f"body differs: rails {a[2][:300]!r}\n      rust  {b[2][:300]!r}")
        elif a[2] != b[2]:
            problems.append("body bytes differ (key order or escaping)")
        # Rust's own responses carry no X-Request-Context-Id; proxied ones do
        if rust_served(b[1]):
            rust_served += 1
            if "etag" in b[1]:
                c = get(rust, path, who, {**(extra or {}), "If-None-Match": b[1]["etag"]})
                if c[0] != 304:
                    problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            diffs += 1
            print(f"{who} {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            same += 1
for who, path in html_cases:
    nav = {"Accept": "text/html", "X-Requested-With": ""}
    a, b = get(rails, path, who, nav), get(rust, path, who, nav)
    if a[0] != b[0]:
        diffs += 1
        print(f"{who} {path} HTML status rails {a[0]} rust {b[0]}")
    else:
        same += 1
        if rust_served(b[1]):
            rust_served += 1
print(f"{same} same, {diffs} differ, {rust_served} served by Rust")
