#!/usr/bin/env python3
"""Conference create with add_to_calendar (w16 media-tail). Twins: Rails acts on a, Rust on b.
Compares the JSON answer and the rows it writes: the conference, its participants, the calendar
event, stream items, and messages, each twin's ids replaced by names."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c", q],
                          capture_output=True, text=True, check=True).stdout.strip()


def create(side, base, form):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
         "Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"])}
    r = urllib.request.Request(f"{base}/courses/{s['course_' + side]}/conferences", method="POST", headers=h,
                               data=urllib.parse.urlencode(form).encode())
    try:
        x = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, x.read().decode()


def norm(text, side, ids):
    for name, v in ids.items():
        text = re.sub(rf"(?<![0-9]){v}(?![0-9])", f"<{name}>", text)
    text = text.replace(f"MT16 cal {side}", "MT16 cal X").replace(f"MT16C-{side}", "MT16C-X").replace(f"cal teacher {side}", "cal teacher X")
    text = re.sub(rf"cal student {side}(\d)", r"cal student X\1", text)
    text = re.sub(rf"mt16cal(s?){side}", r"mt16cal\1X", text)
    return re.sub(r"[A-Za-z0-9]{40}", "<uuid>", text)


def state(side, body):
    conf = json.loads(body).get("id") if body.startswith("{") else None
    cid = s[f"course_{side}"]
    ids = {"course": cid, "teacher": s[f"teacher_{side}"]}
    if conf:
        ids["conf"] = conf
    ev = psql(f"select id from calendar_events where web_conference_id = {conf or 0}")
    if ev:
        ids["event"] = ev
    students = psql(f"select user_id from enrollments where course_id = {cid} and type = 'StudentEnrollment' order by user_id").split()
    for i, u in enumerate(students):
        ids[f"student{i}"] = u
    # participants are read with no ORDER BY, and the twins' rows share heap pages
    body = re.sub(r'"(user_ids|invitees_ids)":\[([\d,]*)\]', lambda m: f'"{m.group(1)}":{sorted(int(x) for x in m.group(2).split(",") if x)}'.replace(" ", ""), body)
    out = [norm(body, side, ids)]
    out.append(psql(f"select title, conference_type, type, start_at, end_at, started_at, settings, created_at, updated_at, context_code, duration from web_conferences where id = {conf or 0}"))
    out.append(psql(f"select user_id, participation_type, created_at, updated_at from web_conference_participants where web_conference_id = {conf or 0} order by user_id"))
    out.append(psql(f"select title, start_at, end_at, all_day, all_day_date, user_id, context_code, effective_context_code, workflow_state, "
                    f"root_account_id is not null, important_dates, blackout_date, time_zone_edited, description, created_at, updated_at from calendar_events where web_conference_id = {conf or 0}"))
    out.append(psql(f"select asset_type, context_type, length(data) from stream_items where asset_id = {conf or 0} and asset_type = 'WebConference'"))
    out.append(psql(f"select m.user_id, m.notification_name, m.subject, m.to, m.workflow_state, length(m.body), length(m.html_body), m.url, m.from_name "
                    f"from messages m where m.context_type = 'CalendarEvent' and m.context_id = {ev or 0} order by m.user_id")
               + " | delayed: " + psql(f"select count(*) from delayed_messages where context_type = 'CalendarEvent' and context_id = {ev or 0}"))
    out.append(psql(f"select updated_at from courses where id = {cid}"))
    return [norm(x, side, ids) for x in out]


start, end = "2026-12-15T17:00:00.000Z", "2026-12-15T18:00:00.000Z"
form = {"web_conference[title]": "Cal one", "web_conference[conference_type]": "BigBlueButton",
        "web_conference[duration]": "60", "web_conference[description]": "",
        "web_conference[user_settings][record]": "true", "web_conference[start_at]": start,
        "web_conference[end_at]": end, "web_conference[calendar_event]": "1"}
a = state("a", create("a", rails, form)[1])
b = state("b", create("b", rust, form)[1])
labels = ["json", "conference", "participants", "calendar event", "stream item", "messages", "course updated_at"]
ok = 0
for label, x, y in zip(labels, a, b):
    if x == y:
        ok += 1; print(f"PASS {label}: {x[:300]}")
    else:
        print(f"FAIL {label}:\n  rails={x}\n  rust ={y}")
print(f"\nResult: {ok}/{len(labels)} identical")
sys.exit(0 if ok == len(labels) else 1)
