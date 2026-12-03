"""Gate 1 case sets for modules-a. Every set has authorized, refused and
logged-out requests; write cases get the full DB row diff."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


XHR = {"X-Requested-With": "XMLHttpRequest"}
PACE_ROWS = lambda s: (
    "SELECT course_pace_id, module_item_id, duration FROM course_pace_module_items ORDER BY id; "
    "SELECT context_id, tag, workflow_state FROM progresses ORDER BY id; "
    "SELECT tag, strand, singleton, run_at FROM delayed_jobs ORDER BY id"
)


def paces(s):
    c, m1, m2, m3 = s["course"], s["m1"], s["m2"], s["m3"]
    out = []
    W = lambda name, path, method, form, who="teacher", **kw: Case(
        name, path, who, method, form=form, write=who == "teacher", rows=PACE_ROWS, **kw)
    for who in ["teacher", "s1", None]:
        out += [
            W(f"web create module {who}", f"/courses/{c}/modules", "POST", {"context_module[name]": "New"}, who, headers=XHR),
            W(f"api create module {who}", f"/api/v1/courses/{c}/modules", "POST", {"module[name]": "New"}, who),
            W(f"web destroy module {who}", f"/courses/{c}/modules/{m1}", "DELETE", {}, who, headers=XHR),
            W(f"api destroy item {who}", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_a1']}", "DELETE", {}, who),
        ]
    out += [
        W("web add_item assignment", f"/courses/{c}/modules/{m3}/items", "POST",
          {"item[type]": "assignment", "item[id]": str(s["a3"])}, headers=XHR),
        W("web add_item sub header", f"/courses/{c}/modules/{m3}/items", "POST",
          {"item[type]": "context_module_sub_header", "item[title]": "Hdr"}, headers=XHR),
        W("api create item assignment", f"/api/v1/courses/{c}/modules/{m3}/items", "POST",
          {"module_item[type]": "Assignment", "module_item[content_id]": str(s["a3"])}),
        W("api create item moved", f"/api/v1/courses/{c}/modules/{m1}/items", "POST",
          {"module_item[type]": "Assignment", "module_item[content_id]": str(s["a3"]), "module_item[position]": "1"}),
        W("api create item page", f"/api/v1/courses/{c}/modules/{m3}/items", "POST",
          {"module_item[type]": "Page", "module_item[page_url]": s["page2_url"]}),
        W("api update item title", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_a1']}", "PUT",
          {"module_item[title]": "A1 renamed"}),
        W("api update item position", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_a1']}", "PUT",
          {"module_item[position]": "3"}),
        W("api update item sub header indent", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_sh']}", "PUT",
          {"module_item[indent]": "1"}),
        W("api update item topic rename", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_d1']}", "PUT",
          {"module_item[title]": "Topic renamed"}),
        W("web update_item assignment", f"/courses/{c}/modules/items/{s['t_a1']}", "PUT",
          {"content_tag[title]": "A1 web"}, headers=XHR),
        W("web update_item header", f"/courses/{c}/modules/items/{s['t_sh']}", "PUT",
          {"content_tag[indent]": "2"}, headers=XHR),
        W("web remove_item page", f"/courses/{c}/modules/items/{s['t_p1']}", "DELETE", {}, headers=XHR),
        W("web remove_item assignment", f"/courses/{c}/modules/items/{s['t_a1']}", "DELETE", {}, headers=XHR),
        W("api destroy item with override", f"/api/v1/courses/{c}/modules/{m2}/items/{s['t_a2']}", "DELETE", {}),
        W("api destroy module", f"/api/v1/courses/{c}/modules/{m1}", "DELETE", {}),
        W("api destroy module with override", f"/api/v1/courses/{c}/modules/{m2}", "DELETE", {}),
        W("web reorder", f"/courses/{c}/modules/reorder", "POST", {"order": f"{m3},{m2},{m1}"}, headers=XHR),
        W("web update module", f"/courses/{c}/modules/{m1}", "PUT", {"context_module[name]": "Ren"}, headers=XHR),
        W("api update module", f"/api/v1/courses/{c}/modules/{m1}", "PUT", {"module[name]": "Ren", "module[position]": "3"}),
        W("api batch delete", f"/api/v1/courses/{c}/modules", "PUT", {"module_ids[]": str(m3), "event": "delete"}),
        W("web reorder student", f"/courses/{c}/modules/reorder", "POST", {"order": f"{m3},{m2},{m1}"}, "s1", headers=XHR),
        W("api update module student", f"/api/v1/courses/{c}/modules/{m1}", "PUT", {"module[name]": "x"}, "s1"),
    ]
    return out


SETS = {"paces": paces}
