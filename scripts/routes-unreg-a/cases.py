"""Gate 1 case sets for routes-unreg-a, on top of groups-a's.
Every set has authorized, refused and logged-out requests."""
import importlib.util, os, re, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("groups_a_cases", os.path.join(_DIR, "groups-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
ER_ROWS = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
_HERE = os.path.dirname(os.path.abspath(__file__))


def no_action(s):
    """Rails routes whose controller lacks the action: ActionNotFound -> 404 page."""
    ids = {"course_id": s["course"], "group_id": s["group"], "account_id": s["root"], "user_id": s["s1_id"],
           "id": 1, "eportfolio_id": 1, "question_bank_id": 1, "quiz_submission_id": 1,
           "assessment_question_id": 1}
    out = []
    for line in open(os.path.join(_HERE, "no_action.tsv")):
        verb, path = line.split("\t")[:2]
        p = re.sub(r"\{(\w+)\}", lambda m: str(ids[m.group(1)]), path)
        if p.startswith("/courses/1/") and verb == "GET":
            p = p  # course 1 is the seeded course
        for who in ["admin", "teacher", "outsider", None]:
            for accept in ["text/html", "application/json"]:
                if accept == "application/json" and who not in ("teacher", None):
                    continue
                out.append(Case(f"na {verb} {p} {who} {accept}", p, who, method=verb, accept=accept,
                                write=verb != "GET", rows=ER_ROWS))
        out.append(Case(f"na {verb} {p} teacher xhr", p, "teacher", method=verb, headers={"X-Requested-With": "XMLHttpRequest"},
                        write=verb != "GET", rows=ER_ROWS))
    return out


SETS["no_action"] = no_action


def block_editor(s):
    """BlockEditorTemplatesApiController with both flags off (their default)."""
    c = s["course"]
    base = f"/api/v1/courses/{c}/block_editor_templates"
    reqs = [("GET", base), ("GET", base + "?include[]=node_tree"), ("POST", base), ("GET", base + "/can_edit"),
            ("PUT", base + "/5"), ("DELETE", base + "/5"), ("POST", base + "/5/publish"),
            ("GET", "/api/v1/courses/999999/block_editor_templates/can_edit"),
            ("POST", "/api/v1/courses/abc/block_editor_templates")]
    out = []
    for verb, p in reqs:
        for who in ["admin", "teacher", "s1", "outsider", None]:
            out.append(Case(f"be {verb} {p} {who}", p, who, method=verb, write=verb != "GET" or p.endswith(("templates", "node_tree")),
                            form={"name": "x"} if verb != "GET" else None, rows=ER_ROWS))
            if verb != "GET" and who in ("teacher", None):
                out.append(Case(f"be {verb} {p} {who} json", p, who, method=verb, write=True,
                                json_body={"name": "x", "node_tree": "{}"}, rows=ER_ROWS))
    return out


SETS["block_editor"] = block_editor


def dates(s):
    """learning_object_dates#show for modules, show/update for files."""
    c = s["course"]
    out = []
    paths = [f"/api/v1/courses/{c}/modules/{s['mod_plain']}/date_details",
             f"/api/v1/courses/{c}/modules/{s['mod_ov']}/date_details",
             f"/api/v1/courses/{c}/modules/{s['mod_ov']}/date_details?per_page=1",
             f"/api/v1/courses/{c}/modules/{s['mod_ov']}/date_details?per_page=1&page=2",
             f"/api/v1/courses/{c}/modules/{s['mod_del']}/date_details",
             f"/api/v1/courses/{c}/modules/999999/date_details",
             f"/api/v1/courses/999999/modules/{s['mod_ov']}/date_details",
             f"/api/v1/courses/{c}/files/{s['cfile']}/date_details",
             f"/api/v1/courses/{c}/files/999999/date_details"]
    for p in paths:
        for who in ["admin", "teacher", "s1", "outsider", None]:
            out.append(Case(f"dd GET {p} {who}", p, who, rows=ER_ROWS))
    for p in paths[-2:]:
        for who in ["teacher", "s1", None]:
            out.append(Case(f"dd PUT {p} {who}", p, who, method="PUT", json_body={"unlock_at": None}, write=True,
                            rows=ER_ROWS))
    return out


SETS["dates"] = dates
