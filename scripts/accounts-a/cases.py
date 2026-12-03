"""Gate 1 case sets for accounts-a, on top of courses-a's. Every set has
authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("courses_a_cases", os.path.join(_DIR, "courses-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
JSON_XHR = {"X-Requested-With": "XMLHttpRequest"}
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
PAGES = ["", "/search", "/settings", "/users", "/permissions", "/sub_accounts", "/avatars", "/statistics",
         "/sis_import", "/theme_editor", "/reports_tab", "/admin_tools", "/calendar_settings", "/reports",
         "/eportfolio_moderation"]


def acct_notfound(s):
    r = s["root"]
    out = []
    for bad in ["abc", "999999", f"{r}x", "sis_account_id:nope", "self", str(r)]:
        for p in PAGES + [f"/users/{s['s1_id']}/delete"]:
            for who in ["admin", "teacher", None]:
                out.append(Case(f"anf /accounts/{bad}{p} {who}", f"/accounts/{bad}{p}", who, accept="text/html", rows=ER_ROWS))
    out.append(Case("anf xhr", "/accounts/abc/settings", "admin", headers=JSON_XHR, rows=ER_ROWS))
    return out


SETS["acct_notfound"] = acct_notfound
