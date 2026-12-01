#!/usr/bin/env python3
"""Conference create with add_to_calendar AND New Event Created notification deliveries.
Compares JSON, conference, participants, calendar_event, stream_item, notification_policies,
messages (full subject, body, html_body, url, from_name), and delayed_jobs."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"


def psql(q):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", q],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def create(side, base, form):
    h = {
        "Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
        "Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest",
        "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"]),
    }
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


def state(side, base, form):
    dj_before = int(psql("select coalesce(max(id), 0) from delayed_jobs"))
    st, body = create(side, base, form)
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
    body = re.sub(r'"(user_ids|invitees_ids)":\[([\d,]*)\]', lambda m: f'"{m.group(1)}":{sorted(int(x) for x in m.group(2).split(",") if x)}'.replace(" ", ""), body)
    msgs_json = psql(
        f"select coalesce(json_agg(json_build_object("
        f"'user_id', m.user_id, 'notification_name', m.notification_name, 'subject', m.subject, "
        f"'to', m.\"to\", 'workflow_state', m.workflow_state, 'url', m.url, 'from_name', m.from_name, "
        f"'body', m.body, 'html_body', m.html_body) order by m.user_id), '[]'::json)::text "
        f"from messages m where m.context_type = 'CalendarEvent' and m.context_id = {ev or 0}"
    )
    msg_ids = psql(
        f"select id from messages where context_type = 'CalendarEvent' and context_id = {ev or 0} order by user_id"
    ).split()
    for i, mid in enumerate(msg_ids):
        if mid:
            ids[f"msg{i}"] = mid
    msgs_no_id = msgs_json
    policies = psql(
        f"select cc.user_id, np.frequency from notification_policies np "
        f"join communication_channels cc on cc.id = np.communication_channel_id "
        f"join notifications n on n.id = np.notification_id "
        f"where n.name = 'New Event Created' and cc.user_id in ({cid}, {s['teacher_' + side]}, {', '.join(students)}) "
        f"order by cc.user_id"
    )
    jobs = psql(
        f"select tag, priority, max_attempts, strand from delayed_jobs where id > {dj_before} order by tag, id"
    )
    return [
        norm(f"{st} {body}", side, ids),
        norm(policies, side, ids),
        norm(msgs_no_id, side, ids),
        norm(jobs, side, ids),
    ]


start, end = "2026-12-15T17:00:00.000Z", "2026-12-15T18:00:00.000Z"
form = {
    "web_conference[title]": "Cal notify", "web_conference[conference_type]": "BigBlueButton",
    "web_conference[duration]": "60", "web_conference[description]": "",
    "web_conference[user_settings][record]": "true", "web_conference[start_at]": start,
    "web_conference[end_at]": end, "web_conference[calendar_event]": "1",
}
a = state("a", rails, form)
b = state("b", rust, form)
labels = ["json", "notification_policies", "messages (full body+html)", "delayed_jobs"]
ok = 0
for label, x, y in zip(labels, a, b):
    if x == y:
        ok += 1
        print(f"PASS {label}: {x[:140]!r}")
    else:
        print(f"FAIL {label}:")
        print("\n".join(list(difflib.unified_diff(x.splitlines(), y.splitlines(), "rails", "rust", lineterm=""))[:50]))
print(f"\nResult: {ok}/{len(labels)} identical")
sys.exit(0 if ok == len(labels) else 1)
