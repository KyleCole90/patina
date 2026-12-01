#!/usr/bin/env python3
"""Non-initiator and other-initiator conference join parity (w16 routes-media-conf)."""
import json, os, re, subprocess, sys, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)
FAKE_LOG = os.environ.get("FAKE_LOG")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c", q],
                          capture_output=True, text=True, check=True).stdout.strip()


def norm(text, side):
    text = re.sub(r"voiceBridge=0+", "voiceBridge=", text)
    for name in ("running", "long_run", "fresh", "course", "t1", "t2", "s", "outsider"):
        text = re.sub(rf"(?<![0-9]){s[f'{name}_{side}']}(?![0-9])", f"<{name}>", text)
    text = re.sub(r"(attendeePW|moderatorPW|password|checksum)=[^&]*", r"\1=<rand>", text)
    text = re.sub(r"instructure_web_conference_[A-Za-z0-9_]+", "<key>", text)
    text = text.replace(f"RMC+join+{side}", "RMC+join+X").replace(f"RMCJ-{side}", "RMCJ-X")
    text = re.sub(rf"RMC(\+| )join(\+| )(teacher1|teacher2|student|outsider)(\+| ){side}", r"RMC\1join\2\3\4X", text)
    text = re.sub(rf"rmcj(t1|t2|s|o){side}_", r"rmcj\1X_", text)
    return text


def fake_calls():
    if not FAKE_LOG or not os.path.exists(FAKE_LOG):
        return []
    return [line.split(" ", 1)[1].strip() for line in open(FAKE_LOG)]


def get_join(base, path, side, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_{side}_p"])
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = L.opener.open(req, timeout=30)
        return r.status, r.headers.get("Location", ""), r.headers.get_all("Set-Cookie") or []
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location", ""), e.headers.get_all("Set-Cookie") or []


def flash_text(base, cookies, loc, side, who):
    cookie_hdr = "; ".join(c.split(";")[0] for c in cookies)
    if not cookie_hdr or "/courses/" not in loc:
        return None
    path = urllib.parse.urlparse(loc).path
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "Cookie": cookie_hdr, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(s[f"{who}_{side}_p"])}
    body = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=30).read().decode()
    for msg in ("That conference is not currently active", "There was an error joining the conference"):
        if msg in body:
            return msg
    return ""


cases = [
    ("student joins running conf", "s", "running"),
    ("student resumes long-running conf", "s", "long_run"),
    ("other teacher initiates fresh conf", "t2", "fresh"),
    ("outsider refused", "outsider", "running"),
    ("logged out", None, "running"),
]
res = {}
for side, base in (("a", rails), ("b", rust)):
    before = len(fake_calls())
    res[side] = []
    for label, who, conf in cases:
        path = f"/courses/{s['course_' + side]}/conferences/{s[f'{conf}_{side}']}/join"
        st, loc, cookies = get_join(base, path, side, who)
        fl = flash_text(base, cookies, loc, side, who) if (who is not None and st == 302) else None
        res[side].append((label, st, norm(loc, side), fl))
    res[side].append(("BBB calls", [norm(c, side) for c in fake_calls()[before:]]))
    db_rows = []
    for conf in ("running", "long_run", "fresh"):
        cid = s[f"{conf}_{side}"]
        db_rows.append(norm(psql(f"select user_id, participation_type from web_conference_participants where web_conference_id = {cid} order by id"), side))
        db_rows.append(norm(psql(f"select user_id, asset_category, action_level from asset_user_accesses where asset_code = 'web_conference_{cid}' order by id"), side))
    res[side].append(("db_rows", db_rows))

ok, n = 0, 0
for x, y in zip(res["a"], res["b"]):
    n += 1
    if x == y:
        ok += 1
        print(f"PASS {x[0]} -> {x[1:] if x[0] != 'db_rows' else 'ok'}")
    else:
        print(f"FAIL {x[0]}:\n  rails={x[1:]}\n  rust ={y[1:]}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
