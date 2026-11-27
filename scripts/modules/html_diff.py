#!/usr/bin/env python3
"""HTML-view parity for modules: status, headers and body of index,
items_html, bulk_items_html and module_html, Rails vs Rust, same DB.
Usage: html_diff.py RAILS_URL RUST_URL SETUP_JSON OUT_DIR"""

import json
import re
import sys
import urllib.error
import urllib.request

rails, rust, s, out = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]
HEADERS = ["content-type", "link", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect())


def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_pid"])
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = opener.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode()


# Per-request values: CSRF tokens and request ids differ on every response.
NORM = [
    (re.compile(r'(name="authenticity_token" value=")[^"]*'), r"\1<T>"),
    (re.compile(r'(<meta name="csrf-token" content=")[^"]*'), r"\1<T>"),
    (re.compile(r'("AUTHENTICITY_TOKEN":")[^"]*'), r"\1<T>"),
    (re.compile(r'("(?:request_id|session_id)":")[^"]*'), r"\1<R>"),
]


def norm(b):
    for rx, rep in NORM:
        b = rx.sub(rep, b)
    return b


# Allowed differences: ERB leaves whitespace runs and two "dead code"
# comments that Rust doesn't emit, and minijinja writes "/" in layout
# attributes as "&#x2f;". Neither changes the parsed DOM's elements,
# attributes or (whitespace-normalized) text.
def dom_text(b):
    b = re.sub(r"<!--.*?-->", "", b, flags=re.S).replace("&#x2f;", "/")
    b = re.sub(r"\s+", " ", b)
    b = re.sub(r" ?([<>]) ?", r"\1", b)
    return re.sub(r'(class|title)=" ?([^"]*?) ?"', r'\1="\2"', b)


def body_eq(a, b):
    if a == b:
        return True
    try:
        ja, jb = json.loads(a), json.loads(b)
    except ValueError:
        return dom_text(a) == dom_text(b)
    if isinstance(ja, dict) and isinstance(jb, dict) and ja.keys() == jb.keys():
        return all(
            dom_text(ja[k].get("html", "")) == dom_text(jb[k].get("html", ""))
            and {**ja[k], "html": ""} == {**jb[k], "html": ""}
            if isinstance(ja[k], dict) and isinstance(jb[k], dict) else ja[k] == jb[k]
            for k in ja
        )
    return ja == jb


c, pc = s["course"], s["public_course"]
mods = {k: s[k] for k in ["m1", "m2", "m3", "m_x", "m_lock"]}
people = ["teacher", "student1", "student2", "observer", "outsider", None]
cases = [(f"/courses/{c}/modules", w) for w in people]
cases.extend((f"/courses/{c}/modules/progressions", w) for w in people)
cases.append((f"/courses/{pc}/modules", None))
for name, m in mods.items():
    for w in people:
        cases.append((f"/courses/{c}/modules/{m}/items_html?page=1&per_page=50", w))
    cases.append((f"/courses/{c}/modules/{m}/items_html?no_pagination=1", "student1"))
cases.append((f"/courses/{c}/modules/{s['m1']}/items_html?page=2&per_page=3", "teacher"))
cases.append((f"/courses/{c}/modules/{s['m1']}/items_html?page=2&per_page=3", "student1"))
ids = "&".join(f"module_ids[]={m}" for m in mods.values())
for w in people:
    cases.append((f"/courses/{c}/modules/bulk_items_html?per_page=50&{ids}", w))
cases.append((f"/courses/{c}/modules/bulk_items_html?per_page=50", "teacher"))
cases.append((f"/courses/{c}/modules/bulk_items_html?per_page=50&module_ids[]=x", "teacher"))
for m in mods.values():
    for w in ["teacher", "student1", "outsider"]:
        cases.append((f"/courses/{c}/modules/{m}/module_html", w))

pl = s["plain"]
for w in ["teacher", "student1", "outsider", None]:
    cases.append((f"/courses/{pl}/modules", w))
for m in s["pm"]:
    for w in ["teacher", "student1", "outsider"]:
        cases.append((f"/courses/{pl}/modules/{m}/items_html?page=1&per_page=50", w))
        cases.append((f"/courses/{pl}/modules/{m}/module_html", w))
pids = "&".join(f"module_ids[]={m}" for m in s["pm"])
for w in ["teacher", "student1"]:
    cases.append((f"/courses/{pl}/modules/bulk_items_html?per_page=50&{pids}", w))

v2 = s["v2"]
for w in ["student1", "observer", "teacher", "outsider", None]:
    cases.append((f"/courses/{v2}/modules", w))

same = diffs = 0
for i, (path, who) in enumerate(cases):
    if f"/courses/{v2}/" in path:
        b, a = send(rust, path, who), send(rails, path, who)
    else:
        a, b = send(rails, path, who), send(rust, path, who)
    ha = {k: a[1].get(k) for k in HEADERS}
    hb = {k: b[1].get(k) for k in HEADERS}
    if hb.get("link"):
        hb["link"] = hb["link"].replace(rust, rails)
    if a[0] == b[0] and ha == hb and body_eq(norm(a[2]), norm(b[2])):
        same += 1
        continue
    diffs += 1
    print(f"DIFF [{i}] GET {path} who={who}: status {a[0]}/{b[0]} headers {ha if ha != hb else 'same'} / {hb if ha != hb else ''}")
    for tag, r in (("rails", a), ("rust", b)):
        with open(f"{out}/{i}.{tag}.html", "w") as f:
            f.write(norm(r[2]))
print(f"html: {same} same, {diffs} differ of {len(cases)}")
sys.exit(1 if diffs else 0)
