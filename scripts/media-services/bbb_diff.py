#!/usr/bin/env python3
"""BigBlueButton's API calls (w16 media-services): the conferences page (recordings and
active? for a started long-running conference) as the teacher and the student, and a
long-running create (resume's active?), twins: Rails acts on a, Rust on b."""
import difflib, json, os, re, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)


def page(label, side, who):
    path = f"/courses/{s['course_' + side]}/conferences"
    a, b = L.fetch(rails, path, f"{who}_{side}"), L.fetch(rust, path, f"{who}_{side}")
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in L.HTML_HEADERS + ["content-security-policy"]:
        if a[1].get(h) != b[1].get(h): probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ea, eb = L.env_of(a[2]), L.env_of(b[2])
    probs += L.env_diff(ea, eb) if ea is not None and eb is not None else ([] if ea == eb else ["ENV missing on one side"])
    ta, ca, da = L.parse_page(a[2]); tb, cb, db = L.parse_page(b[2])
    if (ta, ca) != (tb, cb): probs.append(f"title/body class rails={(ta, ca)!r} rust={(tb, cb)!r}")
    if da != db: probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:40]))
    return probs, b[0]


def create(side, base):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Accept": "application/json, text/javascript, */*",
         "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"])}
    form = {"web_conference[title]": "Long one", "web_conference[conference_type]": "BigBlueButton",
            "web_conference[duration]": "", "web_conference[long_running]": "1", "web_conference[description]": "",
            "web_conference[user_settings][record]": "false"}
    r = urllib.request.Request(f"{base}/courses/{s['course_' + side]}/conferences", method="POST", headers=h,
                               data=urllib.parse.urlencode(form).encode())
    try:
        x = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        x = e
    body = x.read().decode()
    body = re.sub(r'"(id|context_id)":\d+', r'"\1":ID', body)
    body = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', "TS", body)
    body = re.sub(r'conferences/\d+', "conferences/ID", body)
    body = re.sub(r'course_\d+', "course_ID", body).replace(f"/courses/{s['course_' + side]}", "/courses/C")
    body = re.sub(r'"(user_ids|invitees_ids|attendees_ids)":\[[\d,]*\]', lambda m: f'"{m.group(1)}":[{len(m.group(0).split(","))} ids]', body)
    return (x.status if hasattr(x, "status") else x.code), body


ok, n = 0, 0
for label, side, who in [("index teacher", "a", "teacher"), ("index student", "a", "student")]:
    n += 1
    probs, st = page(label, side, who)
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs[:15]]
    else: ok += 1; print(f"PASS {label} -> {st}")
n += 1
a, b = create("a", rails), create("b", rust)
if a == b: ok += 1; print(f"PASS create long-running -> {b[0]}")
else: print(f"FAIL create long-running:\n  rails={a}\n  rust ={b}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
