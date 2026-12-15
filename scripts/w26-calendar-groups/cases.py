"""Additional full-row parity cases for the wave 25 calendar-groups driver."""
import importlib.util
from pathlib import Path

spec = importlib.util.spec_from_file_location("calendar_groups", Path(__file__).resolve().parents[1] / "w25-calendar-groups/cases.py")
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)
Case, NOW, J, H = base.Case, base.NOW, base.J, base.H


def tags(s):
    bulk = f"/api/v1/courses/{s['c1']}/group_categories/bulk_manage_differentiation_tag"
    ops = {"group_category": {"id": s["category"]}, "operations": {"delete": [{"id": s["tag"]}]}}
    cases = []
    for who in ("teacher", "s1", None):
        cases.extend([
            Case(f"delete tag {who}", f"/api/v1/groups/{s['tag']}", who, "DELETE", J, write=True),
            Case(f"delete category {who}", f"/api/v1/group_categories/{s['category']}", who, "DELETE", J, write=True),
            Case(f"bulk delete {who}", bulk, who, "POST", J, write=True, gql=ops),
        ])
    return cases + [Case(f"conference notice {who}", f"/groups/{s['g1']}", who, headers=H) for who in ("s1", "s2", None)]


def locale(s):
    return [Case(f"group stream {who}", f"/groups/{s['g1']}", who, headers=H) for who in ("s1", "s2", None)]


SETS = {"tags": tags, "locale": locale}


def calendar(s):
    e = base.E
    course = f"/courses/{s['c1']}/calendar_events"
    new = base.wc(conference_type="BigBlueButton", title="Call")
    cases = [
        Case("duplicates", e, "teacher", "POST", J,
             {**base.ev(context_code=f"course_{s['c1']}", title="Weekly", **base.T), **new,
              "calendar_event[duplicate][count]": "2", "calendar_event[duplicate][append_iterator]": "true"}, True),
        Case("account conference", f"{e}/{s['g1_ev']}", "s1", "PUT", J, base.ev(title="Account"), True),
        Case("feed table", f"/feeds/calendars/{s['c1_feed']}.ics", headers={"Accept": "*/*"}),
    ]
    for which in ("one", "all", "following"):
        cases.append(Case("series " + which, f"{e}/{s['mid']}", "teacher", "PUT", J, {**base.ev(title="Edited"), **new, "which": which}, True))
    for key in ("asg", "parent", "sub", "deleted"):
        cases.append(Case("due " + key, f"{e}/assignment_{s[key]}", "teacher", "PUT", J, base.ev(start_at=base.T["start_at"]), True))
    for who in ("teacher", "s1", None):
        cases += [
            Case(f"new {who}", f"{course}/new?web_conference[conference_type]=BigBlueButton", who, headers=H),
            Case(f"edit {who}", f"{course}/{s['c1_ev']}/edit?web_conference[id]={s['ev_conf']}", who, headers=H),
            Case(f"edit missing {who}", f"{course}/{s['c1_ev']}/edit?web_conference[id]=999999", who, headers=H),
            Case(f"participants {who}", f"{e}/{s['g1_ev']}?include[]=participants&include[]=web_conference", who, headers=J),
            Case(f"update series {who}", f"{e}/{s['mid']}", who, "PUT", J, {**new, "which": "one"}, True),
        ]
    return cases


def drive(s):
    import json
    path = f"/courses/{s['c1']}/collaborations"
    item = {"title": "Intro", "text": "Start", "url": "http://tool.example.com/launch",
            "ext_canvas_visibility": {"users": [s["lti_user"]], "groups": [s["lti_group"]]}}
    deep = {"contentItems": json.dumps([item])}
    doc = {"collaboration[title]": "Notes", "collaboration[collaboration_type]": "Google Docs", "user[]": s["s1"]}
    cases = []
    for who in ("teacher", "s1", None):
        for label, suffix, method, form in [
            ("create", "", "POST", doc), ("edit", f"/{s['doc']}", "PUT", doc),
            ("generate", f"/{s['nodoc']}", "PUT", doc), ("delete", f"/{s['doc']}", "DELETE", {"delete_doc": "1"}),
            ("open", f"/{s['doc']}", "GET", None), ("external", f"/{s['external']}", "GET", None),
            ("content create", "", "POST", deep), ("content edit", f"/{s['external']}", "PUT", deep),
            ("index", "", "GET", None),
            ("incompatible", "", "POST", {"tool_id": str(s["tool"]), "contentItems": json.dumps([{**item, "url": "https://other.example.com/"}])}),
            ("preferred", "", "POST", {**deep, "tool_id": str(s['tool'])}),
        ]:
            cases.append(Case(f"{label} {who}", path + suffix, who, method, H if method == "GET" else J, form, True))
    cases.append(Case("web update", f"{path}/{s['doc']}", "teacher", "PUT", H, doc, True))
    return cases


SETS.update(calendar=calendar, drive=drive)
