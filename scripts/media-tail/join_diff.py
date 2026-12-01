#!/usr/bin/env python3
"""ConferencesController#join (w16 media-tail). Twins: Rails acts on a, Rust on b.
Compares status, Location (BigBlueButton's random passwords and checksum masked), that the
flash reaches the next page, the BigBlueButton calls (from FAKE_LOG when a fake answers),
and the rows join writes: the conference, its participants, the asset access, the course."""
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
    for name in ("fresh", "ended", "course", "teacher"):
        text = re.sub(rf"(?<![0-9]){s[f'{name}_{side}']}(?![0-9])", f"<{name}>", text)
    text = re.sub(r"(attendeePW|moderatorPW|password|checksum)=[^&]*", r"\1=<rand>", text)
    text = re.sub(r"instructure_web_conference_[A-Za-z0-9_]+", "<key>", text)
    return text.replace(f"MT16+join+{side}", "MT16+join+X").replace(f"MT16-{side}", "MT16-X").replace(f"MT16 join teacher {side}", "T") \
        .replace(f"MT16+join+teacher+{side}", "T").replace(f"mt16join{side}_", "mt16joinX_")


def rows(side):
    out = []
    for conf in ("fresh", "ended"):
        cid = s[f"{conf}_{side}"]
        r = psql(f"select started_at, start_at, end_at, ended_at, conference_key is not null, updated_at from web_conferences where id = {cid}")
        out.append(f"{conf}: {r}")
        st = psql(f"select settings from web_conferences where id = {cid}")
        st = re.sub(r":(user_key|admin_key): \S+", r":\1: <rand>", st)
        out.append(f"{conf} settings: {norm(st, side)}")
        out.append(f"{conf} participants: " + psql(f"select user_id = {s['teacher_' + side]}, participation_type, updated_at from web_conference_participants where web_conference_id = {cid} order by id").replace("\n", "; "))
        out.append(f"{conf} access: " + psql(
            f"select asset_code = 'web_conference_{cid}', asset_category, asset_group_code, view_score, participate_score, action_level, display_name, membership_type, last_access "
            f"from asset_user_accesses where asset_code = 'web_conference_{cid}'"))
    out.append("course updated_at: " + psql(f"select updated_at from courses where id = {s['course_' + side]}"))
    # times the fixture wrote (real clock) aren't join's: only the frozen request time is compared
    return [re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", lambda m: m.group(0) if m.group(0).startswith("2026-11-25 12:00:00") else "<fixture time>", x) for x in out]


def flash_shown(base, res, side):
    cookie = res[1].get("set-cookie", "").split(";")[0]
    loc = res[1].get("location", "")
    if not cookie or "/courses/" not in loc:
        return None
    path = urllib.parse.urlparse(loc).path
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "Cookie": cookie, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"])}
    try:
        body = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=30).read().decode()
    except Exception as e:  # noqa: BLE001
        return f"error {e}"
    return "There was an error joining the conference" in body


def fake_calls():
    if not FAKE_LOG or not os.path.exists(FAKE_LOG):
        return []
    return [line.split(" ", 1)[1].strip() for line in open(FAKE_LOG)]


ok, n = 0, 0
cases = [("teacher joins a fresh conference", "teacher", "fresh"), ("teacher joins an ended conference", "teacher", "ended"),
         ("invited student", "student", "fresh")]
res = {}
for side, base in (("a", rails), ("b", rust)):
    before = len(fake_calls())
    res[side] = []
    for label, who, conf in cases:
        r = L.fetch(base, f"/courses/{s['course_' + side]}/conferences/{s[f'{conf}_{side}']}/join", f"{who}_{side}")
        loc = norm(r[1].get("location", ""), side)
        res[side].append((label, r[0], loc, r[1].get("cache-control"), flash_shown(base, r, side) if r[0] == 302 else None))
    res[side].append(("BigBlueButton calls", [norm(c, side) for c in fake_calls()[before:]]))
    res[side].append(("rows", rows(side)))
for x, y in zip(res["a"], res["b"]):
    n += 1
    if x == y:
        ok += 1
        print(f"PASS {x[0]} -> {x[1:] if x[0] not in ('rows',) else ''}")
    else:
        print(f"FAIL {x[0]}:\n  rails={x[1:]}\n  rust ={y[1:]}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
