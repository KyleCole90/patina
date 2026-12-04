"""Gate 1 case sets for shared-errors, on top of groups-a's (courses-a's,
fuc-tail3's). Every set has authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("groups_a_cases", os.path.join(_DIR, "groups-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
XHR = {"X-Requested-With": "XMLHttpRequest"}
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def writes(s):
    """Web and API-style write handlers' 404 and 401 pages."""
    c, g, ag, cf, gf, cat, co = s["course"], s["group"], s["acct_group"], s["conf"], s["gconf"], s["cat"], s["collab"]
    r = s["root"]
    reqs = [
        # groups: context, group and user lookups; refusals
        ("PUT", f"/groups/999999", {"group[name]": "x"}),
        ("PUT", f"/groups/{g}", {"group[name]": "x"}),
        ("PUT", f"/courses/999999/groups/{g}", {"group[name]": "x"}),
        ("PUT", f"/courses/{c}/groups/999999", {"group[name]": "x"}),
        ("PUT", f"/courses/{c}/groups/{g}", {"group[name]": "x"}),
        ("PUT", f"/accounts/{r}/groups/{ag}", {"group[name]": "x"}),
        ("DELETE", f"/groups/abc", None),
        ("DELETE", f"/courses/abc/groups/{g}", None),
        ("DELETE", f"/courses/{c}/groups/{g}", None),
        ("POST", f"/courses/999999/groups", {"group[name]": "x"}),
        ("POST", f"/courses/{c}/groups", {"group[name]": "x"}),
        ("POST", f"/accounts/999999/groups", {"group[name]": "x"}),
        ("POST", f"/groups", {"group[name]": "x", "course_id": "999999"}),
        ("POST", f"/groups/999999/add_user", {"user_id": str(s["s2_id"])}),
        ("POST", f"/groups/{g}/add_user", {"user_id": "999999"}),
        ("POST", f"/groups/{g}/add_user", {"user_id": str(s["s2_id"])}),
        ("DELETE", f"/groups/999999/remove_user/{s['s1_id']}", None),
        ("DELETE", f"/groups/{g}/remove_user/{s['s1_id']}", None),
        # group categories
        ("GET", f"/group_categories?course_id=999999", None),
        ("POST", f"/courses/999999/group_categories", {"category[name]": "x"}),
        ("POST", f"/courses/{c}/group_categories", {"category[name]": "x"}),
        ("PUT", f"/courses/{c}/group_categories/{cat}", {"category[name]": "x"}),
        ("DELETE", f"/courses/{c}/group_categories/{cat}", None),
        # collaborations
        ("PUT", f"/courses/999999/collaborations/{co}", {"collaboration[title]": "x"}),
        ("PUT", f"/courses/{c}/collaborations/999999", {"collaboration[title]": "x"}),
        ("PUT", f"/courses/{c}/collaborations/{co}", {"collaboration[title]": "x"}),
        ("DELETE", f"/courses/{c}/collaborations/999999", None),
        ("GET", f"/courses/{c}/collaborations/999999", None),
        ("GET", f"/courses/{c}/collaborations/{co}", None),
        # conferences
        ("PUT", f"/courses/{c}/conferences/999999", {"web_conference[title]": "x"}),
        ("PUT", f"/courses/{c}/conferences/{cf}", {"web_conference[title]": "x"}),
        ("DELETE", f"/courses/{c}/conferences/999999", None),
        ("DELETE", f"/courses/{c}/conferences/{cf}", None),
        ("GET", f"/courses/{c}/conferences/999999/recording", None),
        ("GET", f"/courses/{c}/conferences/{cf}/recording", None),
        ("DELETE", f"/courses/{c}/conferences/{cf}/recording", {"recording_id": "1"}),
        ("POST", f"/courses/999999/conferences", {"web_conference[title]": "x"}),
        ("POST", f"/groups/{g}/conferences/999999/close", None),
        # brand configs
        ("GET", f"/accounts/abc/brand_configs", None),
        ("GET", f"/accounts/999999/theme-preview", None),
        ("GET", f"/accounts/{r}/brand_configs", None),
        ("GET", f"/accounts/{r}/theme-preview", None),
        ("POST", f"/accounts/999999/brand_configs", {"brand_config[variables][ic-brand-primary]": "#000000"}),
        ("POST", f"/accounts/{r}/brand_configs/save_to_user_session", {"brand_config_md5": ""}),
        # modules: refusals and item lookups
        ("POST", f"/courses/{c}/modules", {"context_module[name]": "x"}),
        ("PUT", f"/courses/{c}/modules/items/999999", {"content_tag[title]": "x"}),
        ("POST", f"/courses/{c}/modules/reorder", {"order": "1"}),
        # assignments: edit and rubric lookups
        ("GET", f"/courses/{c}/assignments/999999/edit", None),
        ("GET", f"/courses/{c}/assignments/999999/rubric", None),
        ("GET", f"/courses/{c}/assignments/{s['asg_open']}/rubric", None),
    ]
    out = []
    for method, path, form in reqs:
        write = method != "GET"
        for who in ["teacher", "s1", "outsider", None]:
            out.append(Case(f"w {method} {path} {who}", path, who, method, accept=HTML, form=form, write=write, rows=ER_ROWS))
        out.append(Case(f"w {method} {path} s1 xhr", path, "s1", method, accept="application/json, text/javascript, */*; q=0.01",
                        headers=XHR, form=form, write=write, rows=ER_ROWS))
    return out


SETS["writes"] = writes
