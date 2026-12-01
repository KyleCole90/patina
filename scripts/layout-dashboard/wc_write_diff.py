#!/usr/bin/env python3
"""Gate 1 parity for calendar events that create, attach, replace or drop a
web conference (POST/PUT /api/v1/calendar_events with web_conference). Twin
fixtures, one per server; the response, the event, its conference row
(settings parsed), participants and stream items are compared with ids masked.
--rails prints Rails' side only."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
RAILS_ONLY = "--rails" in sys.argv
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000"
RUST = None if RAILS_ONLY else f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

S = runner(r'''
Account.site_admin
root = Account.default
PluginSetting.create!(name: "big_blue_button", settings: { key: "value" }) unless PluginSetting.where(name: "big_blue_button").exists?
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("WCW Teacher")
sides = 2.times.map do
  c = Course.create!(account: root, name: "WCW 101", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  s1 = mk.("WCW Student"); c.enroll_student(s1, enrollment_state: "active")
  s2 = mk.("WCW Invited"); c.enroll_student(s2) # invited, not participating
  conf = WebConference.create!(context: c, user: t, conference_type: "BigBlueButton", title: "Existing")
  e_plain = c.calendar_events.create!(title: "plain", start_at: Time.utc(2040, 3, 1, 15), end_at: Time.utc(2040, 3, 1, 16))
  e_conf = c.calendar_events.create!(title: "has conf", start_at: Time.utc(2040, 3, 2, 15), end_at: Time.utc(2040, 3, 2, 16), web_conference: conf)
  e_conf2 = c.calendar_events.create!(title: "has conf 2", start_at: Time.utc(2040, 3, 3, 15), end_at: Time.utc(2040, 3, 3, 16), web_conference: conf)
  e_plain2 = c.calendar_events.create!(title: "plain 2", start_at: Time.utc(2040, 3, 4, 15), end_at: Time.utc(2040, 3, 4, 16))
  { c: c.id, s1: s1.id, s2: s2.id, conf: conf.id, e_plain: e_plain.id, e_conf: e_conf.id, e_conf2: e_conf2.id, e_plain2: e_plain2.id }
end
puts JSON.generate(token: tok.(t), t: t.id, sides: sides)
''')

def send(base, method, path, form):
    data = urllib.parse.urlencode(form).encode()
    req = urllib.request.Request(base + path, data=data, method=method,
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + S["token"]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def state(side, event_id):
    return runner(f'''
cids = [{side["conf"]}] + CalendarEvent.where(context_type: "Course", context_id: {side["c"]}).where.not(web_conference_id: nil).pluck(:web_conference_id)
cids += WebConference.where(context_type: "Course", context_id: {side["c"]}).pluck(:id)
confs = WebConference.where(id: cids.uniq).order(:id).map do |w|
  a = w.attributes.except("id", "uuid", "created_at", "updated_at", "settings", "context_id", "context_code", "user_id", "root_account_id")
  a["settings"] = w.settings.transform_values {{ |v| v.respond_to?(:iso8601) ? v.iso8601 : v }}
  a["start_at"] = w.start_at&.iso8601; a["end_at"] = w.end_at&.iso8601
  a["participants"] = w.web_conference_participants.order(:user_id).map {{ |p| [p.user_id, p.participation_type] }}
  a["stream_items"] = StreamItem.where(asset_type: "WebConference", asset_id: w.id).map {{ |si| si.stream_item_instances.order(:user_id).pluck(:user_id) }}
  a
end
ev = CalendarEvent.where(id: {event_id or 0}).first
ev ||= CalendarEvent.where(context_type: "Course", context_id: {side["c"]}).order(:id).last
puts JSON.generate(event: ev && {{ title: ev.title, web_conference_id: ev.web_conference_id && (ev.web_conference_id == {side["conf"]} ? "conf" : "other") }}, confs: confs)
''')

def mask(x, side):
    ids = {str(v): f"<{k}>" for k, v in side.items()}
    ids[str(S["t"])] = "<t>"
    def walk(v, key=None):
        if isinstance(v, dict):
            return {k: ("T" if k in ("created_at", "updated_at", "uuid") else walk(y, k)) for k, y in v.items()}
        if isinstance(v, list):
            return [walk(y) for y in v]
        if isinstance(v, int) and not isinstance(v, bool):
            return ids.get(str(v), "N" if key in ("id",) else v)
        if isinstance(v, str):
            v = re.sub(r"conferences/\d+", "conferences/N", v)
            return re.sub(r"\d+", lambda m: ids.get(m.group(0), "N" if len(m.group(0)) > 3 else m.group(0)), v)
        return v
    out = walk(x)
    # conference user ids are plucked without ORDER BY: compared as sets
    def sets(v):
        if isinstance(v, dict):
            for k in ("users", "invitees", "attendees"):
                if isinstance(v.get(k), list):
                    v[k] = sorted(v[k], key=str)
            for y in v.values():
                sets(y)
        elif isinstance(v, list):
            for y in v:
                sets(y)
    sets(out)
    return out

ok = total = 0
def case(label, method, path_key, form_fn, expect_rust=True):
    global ok, total
    total += 1
    out = []
    for base, side in ((RAILS, S["sides"][0]), (RUST, S["sides"][1])):
        if base is None:
            continue
        path = "/api/v1/calendar_events" + (f"/{side[path_key]}" if path_key else "")
        st, body, rust = send(base, method, path, form_fn(side))
        try:
            j = json.loads(body)
        except ValueError:
            j = body
        ev_id = side[path_key] if path_key else (j.get("id") if isinstance(j, dict) else None)
        out.append((st, mask(j, side), mask(state(side, ev_id), side), rust))
    if RAILS_ONLY:
        print(f"== {label}: {out[0][0]}\n  body={json.dumps(out[0][1])[:1800]}\n  state={json.dumps(out[0][2])}")
        return
    (sa, ja, da, _), (sb, jb, db, rust) = out
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if rust != expect_rust: errs.append(f"rust={rust}")
    if ja != jb: errs.append(f"body\n   rails={json.dumps(ja)}\n   rust ={json.dumps(jb)}")
    if da != db: errs.append(f"state\n   rails={json.dumps(da)}\n   rust ={json.dumps(db)}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if not errs else ": " + "; ".join(errs)))

new_conf = lambda s, title="API Test", ctitle="BBB Conference": {
    "calendar_event[context_code]": f"course_{s['c']}", "calendar_event[title]": title,
    "calendar_event[start_at]": "2040-04-01T15:00:00Z", "calendar_event[end_at]": "2040-04-01T16:00:00Z",
    "calendar_event[web_conference][conference_type]": "BigBlueButton", "calendar_event[web_conference][title]": ctitle}
case("create with new conference", "POST", None, new_conf)
case("create from the calendar UI", "POST", None, lambda s: {**new_conf(s, "UI Event", "UI Event"),
     "calendar_event[web_conference][user_settings][scheduled_date]": "2040-04-01T15:00:00.000Z"})
case("create with blank titles", "POST", None, lambda s: new_conf(s, "", ""))
case("create with existing conference", "POST", None, lambda s: {"calendar_event[context_code]": f"course_{s['c']}",
     "calendar_event[title]": "Reuse", "calendar_event[web_conference][id]": str(s["conf"])})
case("create with invalid conference", "POST", None, lambda s: {"calendar_event[context_code]": f"course_{s['c']}",
     "calendar_event[title]": "Bad", "calendar_event[web_conference][title]": "My BBB Conference"})
case("update attaches existing", "PUT", "e_plain", lambda s: {"calendar_event[web_conference][id]": str(s["conf"])})
case("UI edit moves the event and its conference", "PUT", "e_plain", lambda s: {
     "calendar_event[title]": "plain moved", "calendar_event[start_at]": "2040-05-01T15:00:00Z", "calendar_event[end_at]": "2040-05-01T17:00:00Z",
     "calendar_event[web_conference][id]": str(s["conf"]), "calendar_event[web_conference][conference_type]": "BigBlueButton",
     "calendar_event[web_conference][title]": "plain moved",
     "calendar_event[web_conference][user_settings][scheduled_date]": "2040-05-01T15:00:00.000Z",
     "calendar_event[web_conference][user_settings][record]": "false"})
case("update replaces with new", "PUT", "e_conf", lambda s: {"calendar_event[web_conference][conference_type]": "BigBlueButton",
     "calendar_event[web_conference][title]": "My Other BBB Conference"})
case("update invalid", "PUT", "e_plain2", lambda s: {"calendar_event[web_conference][title]": "Bad"})
case("update other field keeps conference", "PUT", "e_conf2", lambda s: {"calendar_event[location_name]": "foo", "calendar_event[title]": "renamed"})
case("update removes with blank", "PUT", "e_conf2", lambda s: {"calendar_event[web_conference]": ""})
if not RAILS_ONLY:
    print(f"{ok}/{total} same")
