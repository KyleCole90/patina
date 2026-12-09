"""Gate 1 case sets for w20 groups. Every set has authorized, refused and
logged-out requests."""
from dataclasses import dataclass, field

ER_ROWS = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "text/html"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


def people_join(s):
    c, ph = s["course"], s["ph"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out.append(Case(f"people tab hidden {who}", f"/courses/{ph}/groups", who, rows=ER_ROWS))
    gm = "SELECT group_id, user_id, workflow_state, moderator FROM group_memberships ORDER BY id"
    for g, q, who in [
        ("jg2", "join=1", "s2"), ("jg2", "join=1", "s1"), ("jg1", "leave=1", "s1"),
        ("jg_full", "join=1", "s1"), ("jg1", "join=1", "outsider"), ("jg2", "join=1", "teacher"),
        ("jg1", "leave=1", "s2"), ("jg2", "join=1", None), ("jg2", "join", "s2"),
        ("jg2", "join=1&leave=1", "s3"), ("group", "leave=1", "s1"),
    ]:
        out.append(Case(f"groups#show {g}?{q} {who}", f"/courses/{c}/groups/{s[g]}?{q}", who, write=True, rows=gm))
        out.append(Case(f"/groups {g}?{q} {who}", f"/groups/{s[g]}?{q}", who, write=True, rows=gm))
    # the same page with no join or leave, after the same restore
    out.append(Case("/groups group plain s1 after restore", f"/groups/{s['group']}", "s1", write=True, rows=gm))
    out.append(Case("course groups#show plain s1 after restore", f"/courses/{c}/groups/{s['group']}", "s1", write=True, rows=gm))
    return out


def group_conf(s):
    out = []
    for g in ["group", "g_api"]:
        for who in ["s1", "s2", "teacher", "outsider", None]:
            out.append(Case(f"group show {g} {who}", f"/groups/{s[g]}", who, rows=ER_ROWS))
    return out


def a11y(s):
    c, scans, other = s["course"], s["scans"], s["other_scan"]
    out = []
    polls = [f"{scans[0]}", f"{scans[0]},{scans[1]},{scans[2]}", "", ",", f"{scans[0]},,", f"{other}",
             "abc", ",".join(str(i) for i in range(1, 12)), f"%20{scans[1]}x"]
    for q in polls:
        for who in ["teacher", "s1", "outsider", None]:
            out.append(Case(f"poll [{q}] {who}", f"/courses/{c}/accessibility/resource_scan/poll?scan_ids={q}", who,
                            accept="application/json", rows=ER_ROWS))
    out.append(Case("poll no ids teacher", f"/courses/{c}/accessibility/resource_scan/poll", "teacher", accept="application/json"))
    rows = ("SELECT id, workflow_state, updated_by_id, updated_at FROM accessibility_issues ORDER BY id;"
            "SELECT id, closed_at, issue_count, updated_at FROM accessibility_resource_scans ORDER BY id")
    for sid, close in [(scans[0], "true"), (scans[1], True), (scans[2], "true"), (scans[0], "false"),
                       (scans[2], "false"), (other, "true"), ("abc", "true"), (999999, "true")]:
        for who in ["teacher", "s1", None]:
            out.append(Case(f"close {sid} {close!r} {who}", f"/courses/{c}/accessibility/resource_scan/{sid}/close_issues",
                            who, method="PATCH", accept="application/json", json_body={"close": close},
                            write=True, rows=rows))
    return out


def a11y_refused(s):
    c = s["course"]
    out = []
    for who in ["s1", "outsider"]:
        for accept, h in [("application/json", XHR), ("text/html", {}), (JSON, XHR)]:
            out.append(Case(f"poll refused {who} {accept[:9]} {bool(h)}",
                            f"/courses/{c}/accessibility/resource_scan/poll?scan_ids={s['scans'][0]}", who,
                            accept=accept, headers=h, rows=ER_ROWS))
    for sub in ["resource_scan", "issue_summary", "course_scan", "preview?content_type=WikiPage&content_id=1"]:
        for who in ["teacher", "outsider", None]:
            for accept, h in [("application/json", {}), ("text/html", {}), (JSON, XHR)]:
                out.append(Case(f"a11y {sub} {who} {accept[:9]} {bool(h)}", f"/courses/{c}/accessibility/{sub}", who,
                                accept=accept, headers=h, rows=ER_ROWS))
    for who in ["admin", "teacher", "s1", None]:
        out.append(Case(f"account a11y {who}", f"/accounts/{s['root']}/accessibility", who, rows=ER_ROWS))
        out.append(Case(f"account a11y xhr {who}", f"/accounts/{s['root']}/accessibility", who, accept=JSON,
                        headers=XHR, rows=ER_ROWS))
    return out


def conf_create(s):
    c, g = s["course"], s["group"]
    rows = ("SELECT id, title, conference_type, user_id, context_type, context_id, duration, settings FROM web_conferences ORDER BY id;"
            "SELECT web_conference_id, user_id, participation_type FROM web_conference_participants ORDER BY 1, 2, 3;"
            "SELECT notification_name, user_id, subject, body, url, workflow_state FROM messages ORDER BY 1, 2, 3;"
            + ER_ROWS)
    out = []
    form = {"web_conference[title]": "Made *Here*", "web_conference[conference_type]": "BigBlueButton",
            "web_conference[duration]": "60"}
    for path, who in [(f"/courses/{c}/conferences", "teacher"), (f"/courses/{c}/conferences", "s1"),
                      (f"/courses/{c}/conferences", None), (f"/groups/{g}/conferences", "s1"),
                      (f"/groups/{g}/conferences", "outsider")]:
        out.append(Case(f"conf create {path} {who}", path, who, method="POST", form=form, write=True, rows=rows))
        out.append(Case(f"conf create user[] {path} {who}", path, who, method="POST",
                        form={**form, f"user[{s['s1_id']}]": "1"}, write=True, rows=rows))
    out.append(Case("conf create json teacher", f"/courses/{c}/conferences", "teacher", method="POST",
                    accept="application/json", form=form, write=True, rows=rows))
    for q in ["page=2", "page=abc", "page=bookmark:", "page=bookmark:zzz", "page=1%0A2", "page=0", "page=-1"]:
        for who in ["s1", "teacher"]:
            out.append(Case(f"for_user {q} {who}", f"/api/v1/conferences?{q}", who, accept="application/json"))
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out.append(Case(f"feed course home {who}", f"/courses/{s['cf']}", who, rows=ER_ROWS))
    return out


def eportfolio(s):
    ep, entry = s["ep"], s["ep_entry"]
    out = []
    for who in ["s1", "s2", None]:
        out.append(Case(f"ep show {who}", f"/eportfolios/{ep}", who, rows=ER_ROWS))
        out.append(Case(f"ep show xhr {who}", f"/eportfolios/{ep}", who, accept=JSON, headers=XHR, rows=ER_ROWS))
        out.append(Case(f"ep feed {who}", f"/feeds/eportfolios/{ep}.atom", who, accept="*/*"))
        out.append(Case(f"ep entry attachment {who}", f"/eportfolios/{ep}/entries/{entry}/files/nouuid", who, rows=ER_ROWS))
        out.append(Case(f"ep entry attachment xhr {who}", f"/eportfolios/{ep}/entries/{entry}/files/nouuid", who,
                        accept=JSON, headers=XHR, rows=ER_ROWS))
    eps = "SELECT id, workflow_state, updated_at FROM eportfolios ORDER BY id"
    for who in ["s2", "s1"]:
        out.append(Case(f"ep destroy html {who}", f"/eportfolios/{ep}", who, method="DELETE", write=True, rows=eps))
    return out


SETS = {"people_join": people_join, "group_conf": group_conf, "a11y": a11y, "a11y_refused": a11y_refused,
        "conf_create": conf_create, "eportfolio": eportfolio}
