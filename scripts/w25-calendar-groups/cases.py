"""Gate 1 case sets for wave 25 calendar-groups (run.sh SET; seed.rb)."""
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


def ev(**kw):
    return {f"calendar_event[{k}]": v for k, v in kw.items()}


def wc(**kw):
    return {f"calendar_event[web_conference][{k}]": v for k, v in kw.items()}


T = dict(start_at="2026-12-22T10:00:00Z", end_at="2026-12-22T11:00:00Z")


def conf_api(s):
    c1, g1, sec1 = s["c1"], s["g1"], s["sec1"]
    new = wc(conference_type="BigBlueButton", title="New conf")
    return [
        Case("create course event new conf", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="A", **T), **new}, True),
        Case("create group event new conf (s1)", E, "s1", "POST", J, {**ev(context_code=f"group_{g1}", title="G", **T), **new}, True),
        Case("create group event new conf (teacher)", E, "teacher", "POST", J, {**ev(context_code=f"group_{g1}", title="G", **T), **new}, True),
        Case("create group event existing group conf", E, "s1", "POST", J, {**ev(context_code=f"group_{g1}", title="G", **T), **wc(id=s["g1_conf"])}, True),
        Case("create section event new conf", E, "teacher", "POST", J, {**ev(context_code=f"course_section_{sec1}", title="S", **T), **new}, True),
        Case("create user event new conf", E, "s1", "POST", J, {**ev(context_code=f"user_{s['s1']}", title="U", **T), **new}, True),
        Case("create rrule event new conf", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="R", rrule="FREQ=DAILY;INTERVAL=1;COUNT=2", **T), **new}, True),
        Case("create duplicates new conf", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="D", **T), "calendar_event[duplicate][count]": "1", **new}, True),
        Case("create child events new conf", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="C"),
             f"calendar_event[child_event_data][0][context_code]": f"course_section_{sec1}",
             "calendar_event[child_event_data][0][start_at]": T["start_at"], "calendar_event[child_event_data][0][end_at]": T["end_at"], **new}, True),
        Case("create invalid event + invalid conf", E, "teacher", "POST", J,
             {**ev(context_code=f"course_{c1}", title="x" * 256, **T), **wc(conference_type="Nope", title="y")}, True),
        Case("create invalid event + conf too long", E, "teacher", "POST", J,
             {**ev(context_code=f"course_{c1}", title="x" * 256, **T), **wc(conference_type="BigBlueButton", title="y" * 256)}, True),
        Case("create other-context conf", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="O", **T), **wc(id=s["c2_conf"])}, True),
        Case("create other-context conf + title", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="O", **T), **wc(id=s["c2_conf"], title="moved")}, True),
        Case("create other-context conf (s1)", E, "s1", "POST", J, {**ev(context_code=f"user_{s['s1']}", title="O", **T), **wc(id=s["c1_conf"])}, True),
        Case("create lti conf attach", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="L", **T), **wc(id=s["lti_conf"])}, True),
        Case("create lti conf new", E, "teacher", "POST", J, {**ev(context_code=f"course_{c1}", title="L", **T),
             **wc(conference_type="LtiConference", title="L"), f"calendar_event[web_conference][lti_settings][tool_id]": s["tool"]}, True),
        Case("update add conf to group event", f"{E}/{s['g1_ev']}", "s1", "PUT", J, {**ev(title="G2"), **new}, True),
        Case("update series event conf", f"{E}/{s['mid']}", "teacher", "PUT", J, {**ev(title="S2"), **new, "which": "one"}, True),
        Case("update parent event conf", f"{E}/{s['parent_ev']}", "teacher", "PUT", J, {**ev(title="P2"), **new}, True),
        Case("update conf event move context", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, {**ev(context_code=f"course_{s['c2']}"), **wc(id=s["ev_conf"])}, True),
        Case("update conf event other-context conf", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, wc(id=s["c2_conf"]), True),
        Case("update conf event lti conf", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, wc(id=s["lti_conf"]), True),
        Case("update conf event invalid + invalid conf", f"{E}/{s['c1_ev']}", "teacher", "PUT", J,
             {**ev(title="x" * 256), **wc(conference_type="Nope", title="n")}, True),
        Case("update conf event title only", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, ev(title="Renamed"), True),
        Case("update conf event start only", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, ev(start_at="2026-12-21T10:00:00Z"), True),
        Case("update conf event detach", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="D"), "calendar_event[web_conference]": ""}, True),
        Case("update conf event new conf", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="N"), **new}, True),
        Case("update conf event s1", f"{E}/{s['c1_ev']}", "s1", "PUT", J, {**ev(title="N"), **new}, True),
        Case("update parent event child data + conf", f"{E}/{s['parent_ev']}", "teacher", "PUT", J, {**ev(title="P3"), **new,
             f"calendar_event[child_event_data][0][context_code]": f"course_section_{sec1}",
             "calendar_event[child_event_data][0][start_at]": T["start_at"], "calendar_event[child_event_data][0][end_at]": T["end_at"]}, True),
        Case("update child event conf", f"{E}/{s['child_ev']}", "teacher", "PUT", J, {**ev(start_at=T["start_at"]), **new}, True),
        Case("update user event conf", f"{E}/{s['user_ev']}", "s1", "PUT", J, {**ev(title="U"), **wc(id=s["c1_conf"])}, True),
        Case("update conf event rrule", f"{E}/{s['c1_ev']}", "teacher", "PUT", J, {**ev(rrule="FREQ=DAILY;INTERVAL=1;COUNT=2"), **wc(id=s["ev_conf"])}, True),
    ]


def conf_web(s):
    c1, g1 = s["c1"], s["g1"]
    new = {"web_conference[conference_type]": "BigBlueButton", "web_conference[title]": "N"}
    cnew = {"calendar_event[web_conference][conference_type]": "BigBlueButton", "calendar_event[web_conference][title]": "N"}
    return [
        Case("form new with web_conference", f"/courses/{c1}/calendar_events/new", "teacher", headers=H, form=None) if False else
        Case("form new with web_conference", f"/courses/{c1}/calendar_events/new?web_conference[conference_type]=BigBlueButton&web_conference[title]=N", "teacher", headers=H),
        Case("form new with web_conference id", f"/courses/{c1}/calendar_events/new?web_conference[id]={s['c1_conf']}", "teacher", headers=H),
        Case("form edit with web_conference", f"/courses/{c1}/calendar_events/{s['c1_ev']}/edit?web_conference[id]={s['c1_conf']}", "teacher", headers=H),
        Case("form new course", f"/courses/{c1}/calendar_events/new", "teacher", headers=H),
        Case("form new group", f"/groups/{g1}/calendar_events/new", "s1", headers=H),
        Case("form new course student", f"/courses/{c1}/calendar_events/new", "s1", headers=H),
        Case("form edit course", f"/courses/{c1}/calendar_events/{s['c1_ev']}/edit", "teacher", headers=H),
        Case("calendar show", "/calendar", "teacher", headers=H),
        Case("calendar show s1", "/calendar", "s1", headers=H),
        Case("conferences index", f"/courses/{c1}/conferences", "teacher", headers=H),
        Case("group conferences index", f"/groups/{g1}/conferences", "s1", headers=H),
        Case("web create with conf", f"/courses/{c1}/calendar_events", "teacher", "POST", J, {**ev(title="W", **T), **cnew}, True),
        Case("web create with conf html", f"/courses/{c1}/calendar_events", "teacher", "POST", H, {**ev(title="W", **T), **cnew}, True),
        Case("web create group with conf", f"/groups/{g1}/calendar_events", "s1", "POST", J, {**ev(title="W", **T), **cnew}, True),
        Case("web update with conf", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="W2"), **cnew}, True),
        Case("web update detach", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="W3"), "calendar_event[web_conference]": ""}, True),
        Case("web update title only", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", J, ev(title="W4"), True),
        Case("web update invalid conf", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="W5"), "calendar_event[web_conference][conference_type]": "Nope", "calendar_event[web_conference][title]": "n"}, True),
        Case("web update invalid conf html", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", H, {**ev(title="W5"), "calendar_event[web_conference][conference_type]": "Nope", "calendar_event[web_conference][title]": "n"}, True),
        Case("web create with conf s1 unauth", f"/courses/{c1}/calendar_events", "s1", "POST", J, {**ev(title="W", **T), **cnew}, True),
        Case("web update with conf id", f"/courses/{c1}/calendar_events/{s['c1_ev']}", "teacher", "PUT", J, {**ev(title="W2"), "calendar_event[web_conference][id]": s["c2_conf"]}, True),
    ]


def icu(s):
    return [Case("groups index tailored locale", "/groups", "s1", headers=H),
            Case("groups index api", "/api/v1/users/self/groups", "s1", headers=J)]


SETS = {"icu": icu, "icu_cs": icu, "icu_de": icu, "conf": lambda s: conf_api(s) + conf_web(s), "wimba": conf_web, "lti": lambda s: conf_web(s) + conf_api(s),
        "conf_api": conf_api, "conf_web": conf_web}
