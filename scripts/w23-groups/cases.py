"""Group, portfolio and accessibility HTTP and database parity cases."""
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


def unordered_json(caseset, data):
    """WebConference plucks these ids from associations without an ORDER BY."""
    if caseset in {"conferences", "refusals", "meeting_events", "event_api"} and isinstance(data, dict):
        conf = data.get("web_conference") if caseset == "event_api" else data
        if isinstance(conf, dict) and "conference_type" in conf:
            for key in ("user_ids", "invitees_ids", "users", "invitees", "attendees"):
                if isinstance(conf.get(key), list):
                    conf[key].sort()
    return data


def portfolios(s):
    ep = f"/eportfolios/{s['ep']}"
    cat = f"{ep}/categories/{s['ep_cat']}"
    entry = f"{ep}/entries/{s['ep_entry']}"
    out = []
    for who in ["s1", "outsider", None]:
        def save(name, path, form, method="POST"):
            out.append(Case(f"{name} {who}", path, who, method=method, form=form,
                            accept=JSON, headers=XHR, write=True))
        save("keyword title", "/eportfolios", {"eportfolio[name]": "The C++! x.y"})
        save("no partial keyword", "/eportfolios", {"eportfolio[name]": "Offers abcXdef"})
        save("update keyword", ep, {"eportfolio[name]": "An OFFER!"}, "PUT")
        save("create category", ep + "/categories", {"eportfolio_category[name]": "offer"})
        save("edit category", cat, {"eportfolio_category[name]": "offer"}, "PUT")
        save("create entry", ep + "/entries", {"eportfolio_entry[name]": "offer",
                                               "eportfolio_entry[eportfolio_category_id]": s["ep_cat"]})
        save("edit content", entry, {"eportfolio_entry[name]": "Clean", "section_count": 2,
                                     "section_1[section_type]": "html", "section_1[content]": "a",
                                     "section_2[section_type]": "rich_text", "section_2[content]": "<b>SpEcIaL!</b>"}, "PUT")
        out.append(Case(f"render new {who}", "/eportfolios", who, method="POST",
                        form={"eportfolio[name]": "n" * 256}, write=True, rows=ER_ROWS))
        out.append(Case(f"legacy sections {who}", ep + "?view=preview", who, write=True))
        out.append(Case(f"named sections {who}", ep + "/home/entry", who, write=True))
        out.append(Case(f"entry by id {who}", entry, who, write=True))
        out.append(Case(f"restore {who}", f"/api/v1/eportfolios/{s['deleted']}/restore", who,
                        method="PUT", accept="application/json", form={"x":1}, write=True))
    out.append(Case("restore admin", f"/api/v1/eportfolios/{s['deleted']}/restore", "admin",
                    method="PUT", accept="application/json", form={"x": 1}, write=True))
    return out

SETS = {"portfolios": portfolios}

def forms(s):
    ep = f"/eportfolios/{s['ep']}"
    cats = ep + "/categories"
    cat = f"{cats}/{s['ep_cat']}"
    entry = f"{ep}/entries/{s['ep_entry']}"
    out = []
    for who in ["s1", "outsider", None]:
        def add(name, path, method="GET", **form):
            out.append(Case(f"{name} {who}", path, who, method=method, form=form or None, write=True))
        add("update", ep, "PUT", **{"eportfolio[name]": "Updated"})
        add("update via patch", ep, "POST", _method="patch", **{"eportfolio[name]": "Updated"})
        add("update invalid", ep, "PATCH", **{"eportfolio[name]": "x"*256})
        add("delete", ep, "DELETE")
        add("delete via post", ep, "POST", _method="delete")
        add("list categories", cats)
        add("show category", cat)
        add("create category", cats, "POST", **{"eportfolio_category[name]": "Second"})
        add("update category", cat, "POST", _method="put", **{"eportfolio_category[name]": "Updated"})
        add("delete category", cat, "DELETE")
        add("create entry", ep + "/entries", "POST", **{"eportfolio_entry[name]": "Second",
                                                       "eportfolio_entry[eportfolio_category_id]": s["ep_cat"]})
        add("delete entry", entry, "DELETE")
        add("delete entry via post", entry, "POST", _method="delete")
    return out

SETS["forms"] = forms


def disabled(s):
    out = []
    base = f"/courses/{s['course']}/accessibility"
    for who in ["teacher", "outsider", None]:
        for path in ["course_scan", "preview", "issue_summary", "resource_scan", "resource_scan/poll"]:
            for accept, headers in [(JSON, XHR), ("text/html", {})]:
                out.append(Case(f"off {path} {who} {accept}", f"{base}/{path}", who,
                                accept=accept, headers=headers, write=True))
        for path in ["course_scan", "preview", "issues", "generate/alt_text", "generate/table_caption"]:
            out.append(Case(f"off post {path} {who}", f"{base}/{path}", who, method="POST",
                            accept=JSON, headers=XHR, form={"x": 1}, write=True))
    return out

SETS["disabled"] = disabled


def issues(s):
    out = []
    base = f"/courses/{s['course']}/accessibility"
    for who in ["teacher", "outsider", None]:
        def add(name, path, method="GET", **data):
            out.append(Case(f"{name} {who}", base + path, who, method=method,
                            accept=JSON, headers=XHR, json_body=data or None, write=True))
        add("queue", "/course_scan", "POST", x=1)
        if "file_issue" not in s:
            continue
        add("file preview", f"/preview?issue_id={s['file_issue']}")
        add("file fix", f"_issues/{s['file_issue']}", "PATCH", workflow_state="resolved", value="alt")
        add("list state", f"_issues/{s['a11y_issue']}", "PATCH", workflow_state=["dismissed"])
        add("list rule", "/preview", "POST", rule=["img-alt"], content_type="Page", content_id=s["a11y_page"])
        add("hash id", "/preview", "POST", rule="img-alt", content_type="Page", content_id={"id": 4})
        add("array id", "/preview", "POST", rule="img-alt", content_type="Page", content_id=[s["a11y_page"]])
        add("bad id", "/preview", "POST", rule="img-alt", content_type="Page", content_id=False)
    return out

SETS.update(issues=issues, limit=issues)


def submissions(s):
    ep = f"/eportfolios/{s['ep']}"
    entry = f"{ep}/entries/{s['ep_entry']}"
    out = []
    for who in ["s1", "outsider", None]:
        out.append(Case(f"recent {who}", ep + "/recent_submissions", who, accept=JSON, headers=XHR, write=True))
        out.append(Case(f"editor {who}", ep + "?view=preview", who, write=True))
        for kind in ["upload", "text", "media_recording", "online_url", "basic_lti_launch"]:
            out.append(Case(f"{kind} {who}", f"{entry}/submissions/{s[kind]}", who, write=True))
    return out

SETS["submissions"] = submissions


def groups(s):
    out = []
    for who in ["admin", "s1", "outsider", None]:
        def add(label, path, method="PUT", accept="application/json", **form):
            out.append(Case(f"{label} {who}", path, who, method=method, accept=accept, form=form, write=True))
        members = [str(s["admin_id"]), str(s["s1_id"])]
        add("account invite", f"/api/v1/group_categories/{s['acct_cat']}/groups", "POST",
            **{"name": "Account test", "invitees[]": members})
        add("account members", f"/api/v1/groups/{s['acct_group']}", **{"members[]": members})
        add("stickiness", f"/api/v1/groups/{s['sis_g2']}", name="ignored", description="ignored",
            max_membership="12", override_sis_stickiness="false")
        g = f"/courses/{s['course']}/groups/{s['sis_g']}"
        for label, url in [("local", "/courses?test=1#top"), ("remote", "https://other.example.net/about"),
                           ("invalid", "bad url")]:
            add(label, g, accept="text/html", **{"group[name]": "New", "return_to": url})
        for label, cat in [("change", s["plain_cat"]), ("wrong context", s["acct_cat"]), ("missing", 999999)]:
            add(label, g, **{"group[name]": "Change", "group[group_category_id]": cat})
        add("root category", f"/groups/{s['sis_g']}", **{"group[name]": "Change", "group[group_category_id]": s["plain_cat"]})
    return out

SETS["groups"] = groups


def categories(s):
    out = []
    for who in ["admin", "teacher", "outsider", None]:
        def post(label, web=False, **data):
            path = f"/courses/{s['course']}/group_categories"
            data.update(name="Équipes", assign_async="1")
            if web:
                data = {f"category[{k}]": v for k, v in data.items()}
            else:
                path = "/api/v1" + path
            out.append(Case(f"{label} {who}", path, who, method="POST",
                            accept=JSON, headers=XHR, form=data, write=True))
        post("max count", create_group_count="204")
        post("size", split_groups="2", create_group_member_count="2")
        post("size by section", split_groups="2", create_group_member_count="2", group_by_section="1")
        post("web groups", web=True, create_group_count="2")
        for sis in ["", "existing", "valid"]:
            out.append(Case(f"category SIS {sis} {who}", f"/api/v1/group_categories/{s['plain_cat']}", who,
                            method="PUT", form={"name": "Renamed", "sis_group_category_id": sis},
                            accept="application/json", write=True))
    return out


def bookmarks(s):
    import base64
    import json
    import urllib.parse
    out = []
    for who in ["teacher", "outsider", None]:
        for page in ["2\nother", "x\n2", ["courses", ["2025-08-01 04:00:00.000000", 1]],
                     ["unknown", ["2025-08-01 04:00:00.000000", 1]], [], ["groups", "bad"],
                     ["courses", ["bad", 1]], ["groups", ["2026-01-01", "wrong"]]]:
            raw = page if isinstance(page, str) else "bookmark:" + base64.urlsafe_b64encode(
                json.dumps(page).encode()).decode().rstrip("=")
            path = "/api/v1/conferences?page=" + urllib.parse.quote(raw, safe="")
            out.append(Case(f"bookmark {page!r} {who}", path, who, accept="application/json", write=True))
    return out


def profiles(s):
    out = []
    for who in ["s1", "teacher", "outsider", None]:
        for token in [s["verifier"], "wrong"]:
            out.append(Case(f"verifier {who} {token == s['verifier']}", f"/eportfolios/{s['ep']}?verifier={token}",
                            who, accept=JSON, headers=XHR, write=True))
    return out


SETS.update(categories=categories, bookmarks=bookmarks, profiles=profiles)


def pages(s):
    out = [
        Case(f"account group {who}", f"/accounts/{s['account_page']}/groups/{s['acct_group']}", who, write=True)
        for who in ["admin", "s1", "outsider", None]
    ]
    out.append(Case("nickname admin", f"/courses/{s['course']}/groups/{s['sis_g']}", "admin", write=True))
    for who in ["teacher", "s1", "outsider", None]:
        for name, value in [("group", s["group"]), ("user", s["s1_id"]),
                            ("course_section", s["section_page"]), ("assessment_question", 999999)]:
            context = f"?{name}_id={value}"
            for route, method in [("groups/new", "GET"), ("group_categories", "GET"), ("group_categories", "POST")]:
                args = {"accept": JSON, "headers": XHR} if route == "group_categories" else {}
                if method == "POST":
                    args["form"] = {"category[name]": "New"}
                out.append(Case(f"context id {who} {name} {method} {route}", f"/{route}{context}",
                                who, method=method, write=True, **args))
        base = f"/courses/{s['course']}/group_unassigned_members?category_id={s['plain_cat']}&per_page=1"
        for page in [1, 2, 4, 5]:
            out.append(Case(f"pagination {page} {who}", f"{base}&page={page}", who,
                            accept=JSON, headers=XHR, write=True))
        for label, path in [
            ("groups filter", f"/courses/{s['course']}/groups?filter[name]=hi"),
            ("groups context", "/groups?context_type[]=Course&context_type[]=Account"),
            ("groups hash", "/groups?context_type[test]=Course"),
            ("context id", f"/courses/0{s['course']}/groups/{s['sis_g']}"),
            ("group id", f"/courses/{s['course']}/groups/0{s['sis_g']}"),
            ("roster", f"/groups/0{s['sis_g']}/users"),
        ]:
            out.append(Case(f"{label} {who}", path, who, write=True))
    return out


SETS["pages"] = pages


def events(s):
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out.append(Case(f"effective event {who}", f"/groups/{s['event_group']}", who, write=True))
        out.append(Case(f"user groups bookmark {who}", "/api/v1/users/self/groups?page=bookmark%3AW10",
                        who, accept="application/json", write=True))
    return out


SETS["events"] = events


def conferences(s):
    out = []
    base = f"/courses/{s['course']}/conferences"
    for who in ["teacher", "outsider", None]:
        def save(label, *, update=False, form=None, **changes):
            data = {"web_conference[duration]": 30, "web_conference[title]": "A meeting",
                    f"user[{s['teacher_id']}]": "1"}
            if not update:
                data["web_conference[conference_type]"] = "BigBlueButton"
            data.update({f"web_conference[{k}]": v for k, v in changes.items()})
            if form:
                data.update(form)
            out.append(Case(f"{label} {who}", base + (f"/{s['conf']}" if update else ""),
                            who, method="PUT" if update else "POST", accept=JSON,
                            headers=XHR, form=data, write=True))
        save("local time", start_at="2026-06-09 12:30:00")
        save("calendar", start_at="2026-06-09 12:30:00", calendar_event="1")
        save("no date", calendar_event="1")
        save("bad date", start_at="not a date")
        save("sync", sync_attendees="1")
        save("settings", form={"web_conference[user_settings][scheduled_date]": "april",
                                "web_conference[user_settings][record]": "true"})
        save("update dates", update=True, start_at="2026-06-10 12:30:00", end_at="2026-06-10 13:00:00")
        save("update sync", update=True, sync_attendees="0")
        save("remove observers", update=True, form={"observers[remove]": "1"})
        many = {f"user[{key}]": "1" for key in range(1000, 1101)}
        save("nested description", update=True, form={"web_conference[description][]": "test"})
        save("nested setting", update=True, form={"web_conference[user_settings][record][]": "true"})
        save("bad settings", update=True, form={"web_conference[user_settings]": "test"})
        save("delayed create", form=many)
        save("delayed update", update=True, form=many)
        for update in [True, False]:
            out.append(Case(f"conference missing {update} {who}", base + (f"/{s['conf']}" if update else ""),
                            who, method="PUT" if update else "POST", accept=JSON,
                            headers=XHR, form={"other": "1"}, write=True))
    return out


SETS["conferences"] = conferences


def exports(s):
    out = []
    for who in ["s1", "outsider", None]:
        for key in ["ep_zip", "blank_zip"]:
            for suffix in ["", ".zip"]:
                out.append(Case(f"export {key} {suffix} {who}", f"/eportfolios/{s[key]}/export{suffix}",
                                who, accept="*/*" if suffix else "text/html", write=True))
        for url in ["https://remote.example.com/view", "/foo"]:
            out.append(Case(f"unverified {url} {who}", "/dashboard/eportfolios", who,
                            headers={"Referer": url}, write=True))
    return out


def placements(s):
    out = []
    for who in ["teacher", "outsider", None]:
        root = f"/courses/{s['course']}/conferences"
        for path in ["/api/v1/conferences", "/api/v1" + root, root]:
            out.append(Case(f"placement {path} {who}", path, who, write=True,
                            accept="application/json" if path.startswith("/api") else "text/html"))
        out.append(Case(f"show conference {who}", root + f"/{s['conf']}", who, write=True))
        for path in [root + f"/{s['conf']}", f"/groups/{s['group']}/conferences/{s['gconf']}"]:
            out.append(Case(f"external xhr {path} {who}", path + "?external_url=missing", who,
                            accept="text/html", headers=XHR, write=True))
            out.append(Case(f"external redirect {path} {who}", path + "?external_url=missing", who, write=True))
    return out


SETS.update(exports=exports, placements=placements)


def roster(s):
    return [Case(f"roster {who}", f"/groups/{s['group']}/users", who, write=True)
            for who in ["s1", "teacher", "outsider", None]]


SETS["roster"] = roster


def collaborations(s):
    out = []
    for who in ["s1", "teacher", "outsider", None]:
        for includes in ("avatar_image_url", "collaborator_lti_id&include[]=avatar_image_url"):
            out.append(Case(f"members {includes} {who}",
                            f"/api/v1/collaborations/{s['members_pad']}/members?include[]={includes}",
                            who, accept=JSON, write=True))
        path = f"/courses/{s['course']}/collaborations/{s['pad']}"
        group = f"/groups/{s['group']}/collaborations/{s['empty_pad']}"
        for label, url, method, form in [
            ("edit title", path, "PUT", {"collaboration[title]": "Updated", "user[]": s["s2_id"]}),
            ("new users", path, "POST", {"_method": "patch", "collaboration[description]": "D",
                                          "user[]": [s["teacher_id"], s["outsider_id"]]}),
            ("new group", path, "PATCH", {"collaboration[title]": "G", "group[]": s["group"]}),
            ("empty title", path, "PUT", {"collaboration[title]": ""}),
            ("bad shape", path, "PUT", {"collaboration[title][]": "ignored"}),
            ("group edit", group, "PUT", {"collaboration[title]": "Updated"}),
            ("group delete", group, "DELETE", {"x": 1}),
        ]:
            out.append(Case(f"{label} {who}", url, who, method=method, form=form, accept=JSON, headers=XHR, write=True))
        for target, url in (("course", path), ("group", group)):
            out.append(Case(f"open {target} {who}", url, who, write=True))
            out.append(Case(f"delete {target} {who}", url, who, method="DELETE", write=True))
            out.append(Case(f"delete form {target} {who}", url, who, method="POST",
                            form={"_method": "delete"}, write=True))
        out.append(Case(f"HTML edit {who}", path, who, method="PUT",
                        form={"collaboration[title]": "HTML"}, write=True))
    return out


SETS["collaborations"] = collaborations


def imports(s):
    out = []
    for who in ["teacher", "outsider", None]:
        base = f"/api/v1/group_categories/{s['plain_cat']}/import"
        for ext in ["csv", "json", "xlsx", "unknown"]:
            out.append(Case(f"extension {ext} {who}", base + "?extension=" + ext, who,
                            method="POST", form={"data": "test"}, accept="application/json", write=True))
        out.append(Case(f"charset {who}", base, who, method="POST",
                        headers={"Content-Type": "text/csv; charset=utf-16"}, accept="application/json", write=True))
        out.append(Case(f"missing attachment {who}", base, who, method="POST",
                        headers={"Content-Type": "multipart/form-data; boundary=none"},
                        accept="application/json", write=True))
    return out


SETS["imports"] = imports


def career(s):
    return [Case(f"career {suffix} {who}", "/dashboard/eportfolios" + suffix, who, write=True)
            for suffix in ["", "?force_classic=1", "?invitation=abc"]
            for who in ["s1", "outsider", None]] + [
        Case(f"career summary {who}", "/api/v1/career/experience_summary", who, accept="application/json", write=True)
        for who in ["s1", "outsider", None]]


def sections(s):
    return [Case(f"nested sections {who}", f"/eportfolios/{s['ep']}/entries/{s['ep_entry']}", who, write=True)
            for who in ["s1", "outsider", None]]


SETS.update(career=career, sections=sections)


def shapes(s):
    out = []
    for who in ["admin", "teacher", "outsider", None]:
        group = f"/api/v1/groups/{s['group']}"
        category = f"/api/v1/group_categories/{s['plain_cat']}/groups"
        for v in [12, False, {}, {"x": 1}, [True], [None, s["s1_id"]]]:
            out.append(Case(f"members {v} {who}", group, who, method="PUT", accept="application/json",
                            json_body={"members": v}, write=True))
        for v in ["invalid", [True], None, [[s["s1_id"], "0"]]]:
            out.append(Case(f"invitees {v} {who}", category, who, method="POST", accept="application/json",
                            json_body={"name": "Shape", "invitees": v}, write=True))
        out.append(Case(f"account export {who}", f"/api/v1/group_categories/{s['acct_cat']}/export",
                        who, accept="text/csv", write=True))
    return out


def horizon(s):
    return [Case(f"horizon {who}", f"/api/v1/group_categories/{s['plain_cat']}/groups", who,
                 method="POST", form={"name": "New"}, accept="application/json", write=True)
            for who in ["teacher", "outsider", None]]


SETS.update(shapes=shapes, horizon=horizon)


def tabs(s):
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        for tab in ["collaborations", "conferences"]:
            path = f"/courses/{s['course']}/{tab}"
            out.append(Case(f"hidden {tab} {who}", path, who, write=True))
            out.append(Case(f"hidden api {tab} {who}", "/api/v1" + path, who, accept="application/json", write=True))
    return out


SETS["tabs"] = tabs


def distribution(s, sections=("0", "1")):
    out = []
    for who in ["teacher", "outsider", None]:
        for by_section in sections:
            out.append(Case(f"sync {by_section} {who}",
                            f"/api/v1/group_categories/{s['plain_cat']}/assign_unassigned_members",
                            who, method="POST", form={"sync": "1", "group_by_section": by_section},
                            accept="application/json", write=True))
            for web in [True, False]:
                path = f"/courses/{s['course']}/group_categories"
                form = {"name": "Study Teams", "split_groups": "1", "create_group_count": "2",
                        "group_by_section": by_section}
                if web:
                    form = {f"category[{k}]": v for k, v in form.items()}
                else:
                    path = "/api/v1" + path
                out.append(Case(f"distribute {web} {by_section} {who}", path, who, method="POST", form=form,
                                accept=JSON, headers=XHR, write=True))
    return out


SETS["distribution"] = distribution


def people(s):
    potential = [
        Case(f"potential {key} {who}", f"/api/v1/groups/{s[key]}/potential_collaborators",
             who, accept=JSON, write=True)
        for key in ("acct_group", "group") for who in ("admin", "s1", "outsider", None)
    ]
    identifiers = [
        Case(f"id {path} {who}", f"/api/v1/{path}", who, accept=JSON, write=True)
        for path in (f"groups/{s['group']}bad", f"groups/0{s['group']}",
                     f"courses/0{s['course']}/groups", f"groups/{s['group']}/users/sis_login_id:missing",
                     f"groups/{s['group']}/memberships/{s['s1_id']}bad")
        for who in ("admin", "outsider", None)
    ]
    return identifiers + potential + [
        Case(f"invite {who} {email}", f"/api/v1/groups/{s['full']}/invite", who, method="POST",
             form={"invitees": email}, accept=JSON, write=True)
        for who in ("teacher", "s1", None)
        for email in ("student.one@example.com", "student.two@example.com", "brand_new@example.com")
    ] + [
        Case(f"{key} people {who} {opts}", f"/api/v1/{controller}/{s[key]}/users{opts}",
             who, accept=JSON, write=True)
        for key, controller in (("acct_cat", "group_categories"), ("acct_group", "groups"), ("group", "groups"))
        for who in ("admin", "teacher", "s1", "outsider", None)
        for opts in ("", "?include[]=email&include[]=sis_user_id", "?exclude[]=pseudonym")
    ]


SETS["people"] = people

SETS["syncbatch"] = lambda s: distribution(s, ("1",))[:3]


def unconfigured(s):
    return [Case(f"LTI {kind} {who}", f"/{kind}s/{s[kind]}/lti_collaborations", who, write=True)
            for kind in ("course", "group") for who in ("teacher", "s1", "outsider", None)]


SETS["unconfigured"] = unconfigured


def refusals(s):
    out = []
    course = f"/courses/{s['course']}/conferences"
    group = f"/groups/{s['group']}/conferences"
    for who in ["teacher", "outsider", None, "fake"]:
        for duration in ["15", "oops"]:
            data = {"web_conference[title]": "New", "web_conference[conference_type]": "BigBlueButton",
                    "web_conference[duration]": duration, f"user[{s['teacher_id']}]": "1"}
            out.append(Case(f"html conference {duration} {who}", course, who, method="POST", form=data, write=True))
        out.append(Case(f"view conference {who}", course + f"/{s['conf']}", who, write=True))
    for who in ["admin", "teacher", "outsider", None]:
        out.append(Case(f"clone account {who}", f"/group_categories/{s['community']}/clone_with_name", who,
                        method="POST", form={"name": "New group category"}, accept=JSON, headers=XHR, write=True))
    for who in ["teacher", "s1"]:
        for update in [False, True]:
            form = {"web_conference[title]": "New", "web_conference[conference_type]": "BigBlueButton",
                    "observers[remove]": "1"}
            out.append(Case(f"group remove {update} {who}", group + (f"/{s['gconf']}" if update else ""), who,
                            method="PUT" if update else "POST", accept=JSON, headers=XHR, form=form, write=True))
    for label, params in [
        ("unknown", {"web_conference[conference_type]": "bogus"}),
        ("settings", {"web_conference[user_settings]": "bad"}),
        ("bad users", {"user": "not a hash"}),
        ("other users", {"user[]": "17"}),
        ("nested", {"web_conference[user_settings][scheduled_date][]": "later"}),
    ]:
        form = {"web_conference[title]": "Room", "web_conference[conference_type]": "BigBlueButton",
                "web_conference[duration]": "20", **params}
        out.append(Case(f"create {label}", course, "teacher", method="POST", accept=JSON,
                        headers=XHR, form=form, write=True))
    return out

SETS["refusals"] = refusals


def meeting_events(s):
    out = []
    base = f"/courses/{s['course']}/conferences/"
    for who in ["teacher", "outsider", None]:
        for label, target, keep in [("new", "conf", True), ("change", "existing", True), ("remove", "existing", False)]:
            form = {"web_conference[title]": "New title", "web_conference[start_at]": "2026-06-10T15:15:00Z",
                    "web_conference[end_at]": "2026-06-10T16:30:00Z", f"user[{s['teacher_id']}]": "1"}
            if keep:
                form["web_conference[calendar_event]"] = "1"
            out.append(Case(f"event {label} {who}", base + str(s[target]), who,
                            method="PUT", accept=JSON, headers=XHR, form=form, write=True))
    return out

SETS["meeting_events"] = meeting_events


def event_api(s):
    out = []
    for who in ["teacher", "outsider", None]:
        def event(label, **fields):
            data = {"calendar_event[context_code]": f"course_{s['course']}", "calendar_event[title]": "Meeting",
                    "calendar_event[start_at]": "2026-07-09T16:00:00Z", "calendar_event[end_at]": "2026-07-09T17:00:00Z"}
            for k, v in fields.items():
                data[f"calendar_event[web_conference][{k}]"] = v
            out.append(Case(f"event api {label} {who}", "/api/v1/calendar_events", who, method="POST",
                            accept="application/json", headers=XHR, form=data, write=True))
        event("missing", id="999999")
        event("invalid", id="nonsense")
        event("unknown", conference_type="Unknown")
        event("long", conference_type="BigBlueButton", title="x"*256)
        event("settings", conference_type="BigBlueButton", user_settings="bad")
        event("create", conference_type="BigBlueButton", title="Linked", **{"user_settings][record][": "true"})
        event("edit", id=s["conf"], title="Update", **{"user_settings][record][": "true"})
        event("type", id=s["conf"], conference_type="Other")
        event("change", id=s["conf"], conference_type="Wimba")
        event("finished", id=s["ended"], title="New title")
        event("list", conference_type="BigBlueButton", **{"title][": "Nested"})
    return out

SETS["event_api"] = event_api


def activity(s):
    return [Case(f"group activity {who}", f"/groups/{s['group']}", who, write=True)
            for who in ["s1", "teacher", "outsider", None]]

SETS["activity"] = activity


def drive(s):
    base = f"/courses/{s['course']}/collaborations"
    out = [Case(f"drive orphan {who}", base + f"/{s['orphan']}", who, method="PUT", accept=JSON, headers=XHR,
                form={"collaboration[title]": "New"}, write=True) for who in ["teacher", "outsider", None]]
    for who in ["s1", "outsider", None]:
        for label, path, verb, form in [
            ("create", base, "POST", {"collaboration[title]": "Notes", "collaboration[collaboration_type]": "Google Docs"}),
            ("update", base + f"/{s['doc']}", "PUT", {"collaboration[title]": "Edit"}),
            ("title", base + f"/{s['doc']}", "PUT", {"collaboration[title]": ""}),
            ("delete", base + f"/{s['doc']}", "DELETE", {"delete_doc": "1"}),
        ]:
            out.append(Case(f"drive {label} {who}", path, who, method=verb, accept=JSON, headers=XHR, form=form, write=True))
            if who == "s1":
                out.append(Case(f"drive {label} html", path, who, method=verb, form=form, write=True))
    return out

SETS["drive"] = drive
