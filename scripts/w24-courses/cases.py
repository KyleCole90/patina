"""Gate 1 cases for w24-courses."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
JSON = "application/json"


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def j(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=JSON, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def reads(s):
    c, lk, st, md = s["course"], s["lk"], s["st"], s["md"]
    out = []
    for who in ["teacher", "student", "outsider", None]:
        out.append(h(f"notebook.json {who}", f"/courses/{c}/notebook.json", who))
        out.append(j(f"notebook.xml {who}", f"/courses/{c}/notebook.xml", who))
        out.append(h(f"statistics {who}", f"/courses/{st}/statistics", who))
        out.append(h(f"modules home {who}", f"/courses/{md}", who))
        out.append(j(f"settings image {who}", f"/api/v1/courses/{st}/settings", who))
        out.append(j(f"settings banner {who}", f"/api/v1/courses/{s['bn']}/settings", who))
    assets = ",".join([f"discussion_topic_{t}" for t in s["lk_topics"]] + [f"assignment_{a}" for a in s["lk_asgs"]])
    for who in ["teacher", "student", "outsider", None]:
        for i in range(3):
            out.append(j(f"locks ties {who} #{i}", f"/courses/{lk}/locks?assets={assets}", who))
    return out


def writes(s):
    lk, st, stuck, pc = s["lk"], s["st"], s["stuck_course"], s["pc"]
    out = []
    a = f"assignment_{s['lk_soon']},assignment_{s['lk_far']},assignment_{s['lk_over']}"
    for who in ["teacher", "student"]:
        out.append(j(f"locks touch {who}", f"/courses/{lk}/locks?assets={a}", who, write=True))
    for i, tc in enumerate(s["tcs"]):
        for tab, form in [("files", {"hidden": "true"}), ("home", {"position": "2"}), ("context_external_tool_5", {"hidden": "false"})]:
            out.append(j(f"tab update cfg{i} {tab}", f"/api/v1/courses/{tc}/tabs/{tab}", "teacher", "PUT", form))
    out.append(j("tab update student", f"/api/v1/courses/{s['tcs'][3]}/tabs/files", "student", "PUT", {"hidden": "true"}))
    out.append(j("tab update logged out", f"/api/v1/courses/{s['tcs'][3]}/tabs/files", None, "PUT", {"hidden": "true"}))
    up = f"/api/v1/courses/{st}"
    for name, form in [
        ("image id", {"course[image_id]": str(s["st_img"])}),
        ("image gone", {"course[image_id]": str(s["st_gone"])}),
        ("image bogus", {"course[image_id]": "abc"}),
        ("image url", {"course[image_url]": "https://example.org/x.png"}),
        ("image both", {"course[image_url]": "https://example.org/x.png", "course[image_id]": str(s["st_img"])}),
        ("remove image", {"course[remove_image]": "1"}),
        ("remove banner", {"course[remove_banner_image]": "1"}),
        ("banner url", {"course[banner_image_url]": "https://example.org/y.png"}),
        ("vis institution", {"course[course_visibility]": "institution"}),
        ("vis public", {"course[course_visibility]": "public"}),
        ("vis bogus", {"course[course_visibility]": "bogus"}),
        ("vis custom", {"course[course_visibility]": "course", "course[custom_course_visibility]": "true",
                        "course[syllabus_visibility_option]": "public", "course[files_visibility_option]": "institution"}),
        ("vis custom off", {"course[custom_course_visibility]": "false"}),
        ("vis custom bad", {"course[custom_course_visibility]": "true", "course[syllabus_visibility_option]": "nope"}),
        ("for_reload", {"course[name]": "R", "for_reload": "1"}),
        ("paces on", {"course[enable_course_paces]": "true"}),
        ("homeroom", {"course[homeroom_course]": "true"}),
    ]:
        out.append(j("update " + name, up, "teacher", "PUT", form))
        out.append(h("web update " + name, f"/courses/{st}", "teacher", "PUT", form))
    for name, form in [("image gone", {"course[image_id]": str(s["st_gone"])}),
                       ("image both", {"course[image_url]": "u", "course[image_id]": str(s["st_img"])}),
                       ("image url", {"course[image_url]": "https://example.org/x.png"})]:
        out.append(j("admin update " + name, up, "admin", "PUT", form))
    for name, form in [
        ("dates", {"course[start_at]": "2026-03-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true"}),
        ("dates bad", {"course[start_at]": "2026-03-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true",
                       "course[course_color]": "zz"}),
    ]:
        out.append(j("update paces " + name, f"/api/v1/courses/{pc}", "teacher", "PUT", form))
    for cid in ["wk", "wk2", "st"]:
        for roles in ["teachers,students", "teachers"]:
            out.append(j(f"update default pages {cid} {roles}", f"/api/v1/courses/{s[cid]}", "teacher", "PUT",
                         {"course[default_wiki_editing_roles]": roles, "update_default_pages": "0"}))
    out.append(j("update homeroom sync", up, "teacher", "PUT",
                 {"course[sync_enrollments_from_homeroom]": "true", "course[homeroom_course_id]": str(s["hr"])}))
    out.append(j("update paces off", f"/api/v1/courses/{pc}", "teacher", "PUT", {"course[enable_course_paces]": "false"}))
    out.append(j("update image student", up, "student", "PUT", {"course[image_id]": str(s["st_img"])}))
    out.append(j("update image logged out", up, None, "PUT", {"course[image_id]": str(s["st_img"])}))
    for name, form in [
        ("stuck name", {"course[name]": "New", "course[start_at]": "2026-01-01T00:00:00Z"}),
        ("stuck override false", {"course[name]": "New", "override_sis_stickiness": "false"}),
        ("stuck override true", {"course[name]": "New", "override_sis_stickiness": "true"}),
    ]:
        out.append(j("update " + name, f"/api/v1/courses/{stuck}", "admin", "PUT", form))
    for name, ct in [("external", "http://evil.example/x"), ("relative", "/foo"), ("blank", ""),
                     ("ctrl", "/foo\x01bar"), ("same host", "http://www.example.com/a")]:
        out.append(h("web update continue_to " + name, f"/courses/{st}", "teacher", "PUT",
                     {"course[name]": "C", "continue_to": ct}))
    sp = f"/api/v1/courses/{st}/settings"
    for name, form in [
        ("paces on", {"enable_course_paces": "true"}),
        ("horizon true", {"horizon_course": "true"}),
        ("horizon false", {"horizon_course": "false"}),
        ("horizon blank", {"horizon_course": ""}),
        ("horizon 0", {"horizon_course": "0"}),
    ]:
        out.append(j("settings " + name, sp, "teacher", "PUT", form))
    out.append(j("settings paces off", f"/api/v1/courses/{pc}/settings", "teacher", "PUT", {"enable_course_paces": "false"}))
    out.append(j("settings horizon student", sp, "student", "PUT", {"horizon_course": "true"}))
    out.append(j("settings horizon logged out", sp, None, "PUT", {"horizon_course": "true"}))
    return out


SETS = {"reads": reads, "writes": writes}
SETS["all"] = lambda s: reads(s) + writes(s)
