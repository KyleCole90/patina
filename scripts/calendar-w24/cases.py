"""Gate 1 case sets for wave 24 calendar (run.sh SET; seed.rb)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "calendar_notify_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calendar-notify", "cases.py"))
_cn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_cn)
Case, NOW = _cn.Case, _cn.NOW

J = {"Accept": "application/json"}
H = {"Accept": "text/html"}
X = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
E = "/api/v1/calendar_events"
A = "/api/v1/appointment_groups"
OVER = "99999999999999999999"


def forms(real):
    """Id forms Rails' readings disagree on, around the real id."""
    r = str(real)
    return [("abc", "abc"), ("12abc", f"{r}abc"), ("space", f"%20{r}"), ("shard0", f"0~{r}"),
            ("neg", f"-{r}"), ("zero", "0"), ("over", OVER), ("nl", f"{r}%0A"), ("real", r)]


def ids(s):
    ev, ag, c1, g1, sec1 = s["single"], s["mc_ag"], s["c1"], s["g1"], s["sec1"]
    out = []
    for tag, x in forms(ev):
        out += [Case(f"event show {tag}", f"{E}/{x}", "teacher", headers=J),
                Case(f"event participants {tag}", f"{E}/{x}/participants", "teacher", headers=J),
                Case(f"event web show {tag}", f"/courses/{c1}/calendar_events/{x}", "teacher", headers=H),
                Case(f"event update {tag}", f"{E}/{x}", "teacher", "PUT", J, {"calendar_event[title]": "n"}, True),
                Case(f"event delete {tag}", f"{E}/{x}", "teacher", "DELETE", J, {}, True),
                Case(f"assignment event show {tag}", f"{E}/assignment_{x.replace(str(ev), str(s['asg']))}", "teacher", headers=J),
                Case(f"calendar event_id {tag}", f"/calendar?event_id={x}", "teacher", headers=H)]
    for tag, x in forms(ag):
        out += [Case(f"ag show {tag}", f"{A}/{x}", "teacher", headers=J),
                Case(f"ag users {tag}", f"{A}/{x}/users", "teacher", headers=J),
                Case(f"ag web {tag}", f"/appointment_groups/{x}", "teacher", headers=H)]
    for tag, x in forms(s["s1"]) + [("sis", "sis_user_id:S1SIS"), ("self", "self")]:
        out += [Case(f"user_index {tag}", f"/api/v1/users/{x}/calendar_events", "s1", headers=J),
                Case(f"user ctx event {tag}", f"/users/{x}/calendar_events/{s['user_ev']}", "s1", headers=H)]
    for tag, x in forms(c1) + [("sis", "sis_course_id:C1SIS"), ("hex", "hex:sis_course_id:43315349")]:
        out += [Case(f"timetable get {tag}", f"/api/v1/courses/{x}/calendar_events/timetable", "teacher", headers=J),
                Case(f"course ctx event {tag}", f"/courses/{x}/calendar_events/{s['single']}", "teacher", headers=H)]
    for tag, x in forms(g1) + [("sis", "sis_group_id:G1SIS")]:
        out += [Case(f"group calendar {tag}", f"/groups/{x}/calendar", "s1", headers=H)]
    for tag, x in forms(sec1) + [("sis", "sis_section_id:SEC1"), ("int", f"sis_integration_id:INT2")]:
        out += [Case(f"section event {tag}", f"/course_sections/{x}/calendar_events/{s['single']}", "teacher", headers=H),
                Case(f"timetable events {tag}", f"/api/v1/courses/{c1}/calendar_events/timetable_events", "teacher", "POST", J,
                     {"course_section_id": x, "events[][start_at]": "2026-12-21T10:00:00Z", "events[][end_at]": "2026-12-21T11:00:00Z"}, True)]
    for tag, x in [("abc", "abc"), ("12abc", f"{s['s1']}abc"), ("neg", f"-{s['s1']}"), ("zero", "0"), ("over", OVER), ("real", str(s["s1"]))]:
        out.append(Case(f"reserve participant {tag}", f"{E}/{s['mc_slot2']}/reservations/{x}", "teacher", "POST", J, {}, True))
        out.append(Case(f"reserve participant s1 {tag}", f"{E}/{s['mc_slot2']}/reservations/{x}", "s1", "POST", J, {}, True))
    for tag, x in forms(s["root"]) + [("default", "default"), ("site_admin", "site_admin")]:
        out.append(Case(f"account calendar {tag}", f"/api/v1/account_calendars/{x}", "admin", headers=J))
    return out


def rrule(s):
    """RRULE create and series update cases (the rrule gem's port)."""
    ev = lambda **kw: {f"calendar_event[{k}]": v for k, v in kw.items()}
    c = f"course_{s['c1']}"
    mon = "2026-12-21T10:00:00Z"
    rules = [
        "FREQ=DAILY;INTERVAL=1;COUNT=3", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE,FR;COUNT=7",
        "FREQ=WEEKLY;INTERVAL=1;BYDAY=MO;UNTIL=20270201T000000Z", "FREQ=MONTHLY;INTERVAL=1;BYDAY=2TU;COUNT=4",
        "FREQ=MONTHLY;INTERVAL=1;BYMONTHDAY=31;COUNT=5", "FREQ=MONTHLY;INTERVAL=1;BYDAY=-1FR;COUNT=3",
        "FREQ=YEARLY;INTERVAL=1;BYMONTH=2;BYMONTHDAY=29;COUNT=2", "FREQ=YEARLY;INTERVAL=1;BYDAY=1MO;BYMONTH=9;COUNT=3",
        "FREQ=HOURLY;INTERVAL=5;COUNT=6", "FREQ=MINUTELY;INTERVAL=90;COUNT=4", "FREQ=SECONDLY;INTERVAL=3600;COUNT=3",
        "FREQ=DAILY;INTERVAL=1;BYHOUR=8,20;BYMINUTE=15;COUNT=5", "FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,TU;BYSETPOS=-1;COUNT=3",
        "FREQ=MONTHLY;INTERVAL=1;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=4", "FREQ=YEARLY;INTERVAL=1;BYWEEKNO=1;BYDAY=MO;COUNT=3",
        "FREQ=YEARLY;INTERVAL=1;BYYEARDAY=1,-1;COUNT=4", "FREQ=WEEKLY;INTERVAL=1;BYMONTH=1;COUNT=3",
        "FREQ=WEEKLY;INTERVAL=1;WKST=SU;BYDAY=SU,SA;COUNT=4", "FREQ=DAILY;INTERVAL=1;UNTIL=20261224",
        "FREQ=DAILY;INTERVAL=1;UNTIL=2026-12-24T10:00:00Z", "FREQ=DAILY;INTERVAL=1;UNTIL=20261224T100000",
        "FREQ=DAILY;INTERVAL=1;COUNT=010", "FREQ=DAILY;INTERVAL=0x2;COUNT=3", "FREQ=DAILY;INTERVAL=2abc;COUNT=3",
        "RRULE:FREQ=DAILY;INTERVAL=1;COUNT=2", "FREQ=DAILY;INTERVAL=1;COUNT=2;BYDAY=mo", "FREQ=DAILY;BYHOUR=;INTERVAL=1;COUNT=2",
        "FREQ=DAILY;INTERVAL=1;COUNT=2;BYHOUR=25", "FREQ=DAILY;INTERVAL=1;COUNT=2;BYHOUR=24", "FREQ=DAILY;INTERVAL=1;COUNT=2;BYMINUTE=-1",
        "FREQ=WEEKLY;INTERVAL=1;BYDAY=MO;WKST=XX;COUNT=2", "FREQ=YEARLY;INTERVAL=1;BYDAY=1MO;BYMONTH=13;COUNT=2",
        "FREQ=YEARLY;INTERVAL=1;BYDAY=1MO;BYMONTH=-1;COUNT=2", "FREQ=MONTHLY;INTERVAL=1;BYDAY=60MO;COUNT=2",
        "FREQ=MONTHLY;INTERVAL=1;BYDAY=-60MO;COUNT=2", "FREQ=FOO;INTERVAL=1;COUNT=2", "FREQ=DAILY;INTERVAL=1;COUNT",
        "FREQ=DAILY;INTERVAL=1;UNTIL=abcdefgh", "FREQ=DAILY;INTERVAL=1;UNTIL=20261224junk", "FREQ=DAILY;INTERVAL=1;UNTIL=2026-12-24",
        "FREQ=DAILY;INTERVAL=1;UNTIL=20261224T100000+0900", "FREQ=DAILY;INTERVAL=1;UNTIL=20261224T100000 EST",
        "FREQ=DAILY;INTERVAL=1;UNTIL=20261224T100000 JST", "FREQ=DAILY;INTERVAL=1;UNTIL=26-12-24",
        "FREQ=DAILY;INTERVAL=1;COUNT=401", "FREQ=DAILY;INTERVAL=1;UNTIL=20290101T000000Z", "FREQ=MONTHLY;INTERVAL=1;BYMONTHDAY=-1;COUNT=3",
        "FREQ=DAILY;INTERVAL=1;COUNT=3;BYSETPOS=0", "FREQ=WEEKLY;INTERVAL=1;COUNT=3;BYMONTHDAY=5",
        "FREQ=DAILY;INTERVAL=1;COUNT=3;BYMONTH=1", "FREQ=YEARLY;INTERVAL=1;BYMONTHDAY=15;COUNT=3",
        " FREQ=DAILY;INTERVAL=1;COUNT=2", "FREQ=DAILY;INTERVAL=1;COUNT=2;UNTIL=20261222T000000Z", "FREQ=DAILY;INTERVAL=1;COUNT=1_0",
        "FREQ=DAILY;INTERVAL=1;COUNT=08", "FREQ=DAILY;INTERVAL=1;COUNT=3;BYMINUTE=0,30;BYSECOND=59",
        "FREQ=MINUTELY;INTERVAL=1;BYHOUR=10;COUNT=3", "FREQ=HOURLY;INTERVAL=1;BYDAY=TU;COUNT=3",
        "FREQ=MINUTELY;INTERVAL=7;BYMONTHDAY=25;COUNT=2", "FREQ=SECONDLY;INTERVAL=1;BYDAY=WE;COUNT=2",
        "FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,,TU;COUNT=2", "FREQ=WEEKLY;INTERVAL=1;BYDAY=+1MO;COUNT=2",
        "FREQ=MONTHLY;INTERVAL=3;BYDAY=1MO,-1SU;COUNT=4", "FREQ=YEARLY;INTERVAL=1;BYDAY=20MO;COUNT=2",
        "FREQ=DAILY;INTERVAL=1;COUNT=2;BYYEARDAY=356,357", "FREQ=WEEKLY;INTERVAL=1;BYDAY=TU;BYWEEKNO=52,-1;COUNT=3",
    ]
    out = [Case(f"rrule {r}", E, "teacher", "POST", J,
                ev(context_code=c, title="r", start_at=mon, end_at="2026-12-21T11:00:00Z", rrule=r), True) for r in rules]
    for tag, tz, start, r in [
        ("ny dst daily", "America/New_York", "2027-03-12T15:00:00Z", "FREQ=DAILY;INTERVAL=1;COUNT=4"),
        ("ny gap hourly", "America/New_York", "2027-03-14T05:30:00Z", "FREQ=HOURLY;INTERVAL=1;COUNT=4"),
        ("ny fall hourly", "America/New_York", "2026-11-01T04:30:00Z", "FREQ=HOURLY;INTERVAL=1;COUNT=4"),
        ("rails name", "Eastern Time (US & Canada)", "2027-03-12T15:00:00Z", "FREQ=DAILY;INTERVAL=1;COUNT=4"),
        ("bogus zone", "Bogus/Zone", mon, "FREQ=DAILY;INTERVAL=1;COUNT=2"),
        ("empty zone", "", mon, "FREQ=DAILY;INTERVAL=1;COUNT=2"),
        ("kolkata until", "Asia/Kolkata", mon, "FREQ=DAILY;INTERVAL=1;UNTIL=20261223T000000"),
    ]:
        out.append(Case(f"rrule zone {tag}", E, "teacher", "POST", J,
                        ev(context_code=c, title="z", start_at=start, rrule=r, time_zone_edited=tz), True))
    out.append(Case("rrule no start", E, "teacher", "POST", J, ev(context_code=c, title="n", rrule="FREQ=DAILY;INTERVAL=1;COUNT=2"), True))
    for key, which, r in [("head", "all", "FREQ=DAILY;INTERVAL=1;COUNT=2"), ("mid", "following", "FREQ=WEEKLY;INTERVAL=1;BYDAY=TU;COUNT=2"),
                          ("head", "all", "FREQ=FOO;INTERVAL=1;COUNT=2"), ("head", "all", "FREQ=WEEKLY;INTERVAL=1;BYDAY=MO;WKST=XX;COUNT=2"),
                          ("single", "all", "FREQ=HOURLY;INTERVAL=2;COUNT=3"), ("mid", "all", "FREQ=MONTHLY;INTERVAL=1;BYDAY=-1FR;COUNT=3")]:
        out.append(Case(f"rrule update {key} {which} {r}", f"{E}/{s[key]}", "teacher", "PUT", J,
                        {**ev(rrule=r, start_at=mon, end_at="2026-12-21T11:00:00Z"), "which": which}, True))
    return out


SETS = {"ids": ids, "rrule": rrule}
