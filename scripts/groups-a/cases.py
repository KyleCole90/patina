"""Gate 1 case sets for groups-a, on top of courses-a's (and fuc-tail3's).
Every set has authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("courses_a_cases", os.path.join(_DIR, "courses-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def notfound(s):
    c, g = s["course"], s["group"]
    out = []
    ctx_pages = ["groups", "collaborations", "lti_collaborations", "conferences", "groups/new"]
    for bad in ["abc", f"{c}x", "999999"]:
        for p in ctx_pages:
            for who in ["teacher", "outsider", None]:
                out.append(Case(f"nf /courses/{bad}/{p} {who}", f"/courses/{bad}/{p}", who, accept="text/html", rows=ER_ROWS))
    for bad in ["abc", f"{g}x", "999999"]:
        for p in ["", "/collaborations", "/lti_collaborations", "/conferences"]:
            for who in ["s1", "outsider", None]:
                out.append(Case(f"nf /groups/{bad}{p} {who}", f"/groups/{bad}{p}", who, accept="text/html", rows=ER_ROWS))
    for bad in ["abc", "999999"]:
        for who in ["admin", "outsider", None]:
            out.append(Case(f"nf /accounts/{bad}/groups {who}", f"/accounts/{bad}/groups", who, accept="text/html", rows=ER_ROWS))
    for p in [f"/courses/{c}/groups/abc", f"/courses/{c}/groups/999999", f"/courses/{c}/conferences/abc",
              f"/courses/{c}/conferences/999999", f"/groups/{g}/conferences/abc", f"/courses/{c}/conferences/abc/join",
              f"/courses/{c}/conferences/abc/settings", f"/courses/{c}/conferences", f"/groups/{g}/conferences",
              f"/courses/{c}/collaborations", f"/groups/{g}/collaborations", f"/groups/{g}/conferences/5/join",
              f"/groups/{g}/conferences/5/settings"]:
        for who in ["teacher", "s1", "outsider", None]:
            out.append(Case(f"nf {p} {who}", p, who, accept="text/html", rows=ER_ROWS))
    return out


SETS["gnotfound"] = notfound


def confnf(s):
    c, g, cf, gf = s["course"], s["group"], s["conf"], s["gconf"]
    out = []
    for p in [f"/courses/{c}/conferences/abc", f"/courses/{c}/conferences/999999", f"/courses/{c}/conferences/{cf}",
              f"/courses/{c}/conferences/{gf}", f"/groups/{g}/conferences/abc", f"/groups/{g}/conferences/{gf}",
              f"/groups/{g}/conferences/{cf}", f"/courses/{c}/conferences/abc/join", f"/courses/{c}/conferences/{gf}/join",
              f"/groups/{g}/conferences/abc/join", f"/courses/{c}/conferences/abc/settings",
              f"/courses/{c}/conferences/{cf}x/settings", f"/groups/{g}/conferences/999999/settings",
              f"/courses/{c}/conferences", f"/groups/{g}/conferences"]:
        for who in ["teacher", "s1", "outsider", None]:
            out.append(Case(f"cnf {p} {who}", p, who, accept="text/html", rows=ER_ROWS))
    return out


SETS["confnf"] = confnf
