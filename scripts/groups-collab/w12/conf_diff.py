#!/usr/bin/env python3
"""Gate 1: conferences#create (Wimba, BigBlueButton) and #close, twin fixtures, plus DB rows."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
S = json.load(open(setup))
HDRS = ["content-type", "cache-control", "pragma", "location"]

def send(base, s, path, who, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json, text/javascript, */*",
         "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    r = urllib.request.Request(base + path, method="POST", headers=h, data=urllib.parse.urlencode(form).encode())
    try:
        x = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, {k.lower(): v for k, v in x.headers.items()}, x.read().decode()

def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{slot}",
                           "-AtF", "\t", "-c", sql], capture_output=True, text=True, check=True).stdout

def norm(side, s, text):
    t = re.sub(r'\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?( ?Z)?', 'TS', text)
    t = re.sub(r'\b[A-Za-z0-9]{40}\b', 'UUID', t)
    t = re.sub(r'"id": ?\d+', '"id":ID', t)
    t = re.sub(r'(?m)^id: \d+$', 'id: ID', t)
    t = re.sub(r'conferences/\d+', 'conferences/ID', t)
    for k, val in sorted(s.items(), key=lambda kv: -len(str(kv[1]))):
        t = re.sub(rf'(?<!\d){val}(?!\d)', f"<{k}>", t)
    return t.replace(f" {side}", " SIDE").replace(f"_{side}@", "_SIDE@")

def user_ids_sorted(text):
    # participant ids come from `pluck` without ORDER BY: compare them as sets
    try:
        v = json.loads(text)
    except Exception:
        return text
    if isinstance(v, dict):
        for k in ("user_ids", "invitees_ids", "attendees_ids"):
            if isinstance(v.get(k), list):
                v[k] = sorted(v[k])
    return json.dumps(v)

def state(s, side):
    c = s["course"]
    q = f"""select w.title, w.type, w.conference_type, w.context_type, w.duration, coalesce(w.description,'<nil>'),
              w.settings, w.context_code, w.added_user_ids, w.uuid ~ '^[A-Za-z0-9]{{40}}$', w.start_at is null, w.end_at is null,
              w.ended_at is not null, w.root_account_id = (select root_account_id from courses where id={c}),
              (select string_agg(p.user_id||':'||p.participation_type, ',' order by p.user_id) from web_conference_participants p where p.web_conference_id=w.id),
              (select si.data from stream_items si where si.asset_type='WebConference' and si.asset_id=w.id),
              (select string_agg(i.user_id||':'||coalesce(i.workflow_state,'nil')||':'||i.hidden, ',') from stream_item_instances i join stream_items si on si.id=i.stream_item_id where si.asset_type='WebConference' and si.asset_id=w.id)
            from web_conferences w where (w.context_type='Course' and w.context_id={c}) or (w.context_type='Group' and w.context_id={s['group']})
            order by w.title"""
    return norm(side, s, psql(q))

C, G = "/courses/{course}/conferences", "/groups/{group}/conferences"
WIMBA = {"web_conference[title]": "Wimba one", "web_conference[conference_type]": "Wimba",
         "web_conference[duration]": "60", "web_conference[description]": "desc", "user[all]": "1"}
BBB = {"web_conference[title]": "BBB one", "web_conference[conference_type]": "BigBlueButton",
       "web_conference[duration]": "60", "web_conference[user_settings][record]": "true",
       "web_conference[user_settings][enable_waiting_room]": "false", "web_conference[user_settings][share_webcam]": "true",
       "web_conference[long_running]": "0", "web_conference[description]": "", "web_conference[start_at]": "",
       "web_conference[end_at]": "", "web_conference[calendar_event]": "0"}
CASES = [
    (C, "student", lambda s: WIMBA),  # refused: no create_conferences
    (C, "outsider", lambda s: WIMBA),  # refused
    (C, None, lambda s: WIMBA),  # anonymous
    (C, "teacher", lambda s: WIMBA),
    (C, "teacher", lambda s: dict(BBB, **{"user[%d]" % s["student_id"]: "1", "user[%d]" % s["student2_id"]: "0"})),
    (C, "teacher", lambda s: {"web_conference[title]": "", "web_conference[conference_type]": "BigBlueButton",
                              "web_conference[duration]": "30", "observers[remove]": "1"}),
    (G, "student", lambda s: dict(WIMBA, **{"web_conference[title]": "Group one"})),
    # the React form's payload (`ui/features/conferences/index.jsx`)
    (C, "teacher", lambda s: {"_method": "POST", "title": "UI one", "web_conference[title]": "UI one",
                              "conference_type": "BigBlueButton", "web_conference[conference_type]": "BigBlueButton",
                              "duration": "60", "web_conference[duration]": "60", "user_settings[record]": "1",
                              "web_conference[user_settings][record]": "1",
                              "web_conference[user_settings][enable_waiting_room]": "0", "long_running": "0",
                              "web_conference[long_running]": "0", "description": "", "web_conference[description]": "",
                              "user[all]": "0", "observers[remove]": "0", "web_conference[start_at]": "null",
                              "web_conference[end_at]": "null", "web_conference[calendar_event]": "0",
                              "user[%d]" % s["student_id"]: "1",
                              "web_conference[user_settings][share_webcam]": "1",
                              "web_conference[user_settings][share_microphone]": "0",
                              "web_conference[user_settings][share_other_webcams]": "1",
                              "web_conference[user_settings][send_public_chat]": "1",
                              "web_conference[user_settings][send_private_chat]": "0"}),
    ("/courses/{course}/conferences/{close}/close", "student", lambda s: {}),  # refused
    ("/courses/{course}/conferences/{close}/close", "teacher", lambda s: {}),
    ("/courses/{course}/conferences/{close}/close", "teacher", lambda s: {}),  # already closed
]
ok = 0
for path, who, mkform in CASES:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        s = S[side]
        st, h, b = send(base, s, path.format(**s), who, mkform(s))
        out[side] = (st, {k: h.get(k) for k in HDRS}, norm(side, s, user_ids_sorted(b)))
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"POST {path} as {who} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        for side in ("rails", "rust"):
            print(f"  {side}: {out[side][1]} {out[side][2][:1500]}")
sr, su = state(S["rails"], "rails"), state(S["rust"], "rust")
print("DB state", "SAME" if sr == su else "DIFF")
if sr != su:
    import difflib
    print("\n".join(difflib.unified_diff(sr.splitlines(), su.splitlines(), "rails", "rust", lineterm="")))
print(f"{ok}/{len(CASES)} identical")
sys.exit(0 if ok == len(CASES) and sr == su else 1)
