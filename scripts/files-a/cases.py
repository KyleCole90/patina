"""Gate 1 case sets for files-a, on top of fuc-tail3's."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("fuc_tail3_cases", os.path.join(_DIR, "fuc-tail3", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)

HTML = "text/html"
XHR = {"X-Requested-With": "XMLHttpRequest"}


def files_index(s):
    """files#index for users with several enrollments (and groups)."""
    out = []
    for who in ["admin", "teacher", "s1", "s2", "outsider", None]:
        out.append(Case(f"user files {who}", "/files", who, accept=HTML))
        out.append(Case(f"user files self {who}", "/users/self/files", who, accept=HTML))
    return out


def notfound(s):
    """get_context's 404 page on account files and smart search."""
    root, c = s["root"], s["course"]
    out = []
    for who in ["admin", "teacher", "s1", None]:
        out += [
            Case(f"account files ok {who}", f"/accounts/{root}/files", who, accept=HTML),
            Case(f"account files missing {who}", "/accounts/999999/files", who, accept=HTML),
            Case(f"account files text {who}", "/accounts/abc/files", who, accept=HTML),
            Case(f"account files missing xhr {who}", "/accounts/999999/files", who, accept=HTML, headers=XHR),
            Case(f"smart search ok {who}", f"/courses/{c}/search", who, accept=HTML),
            Case(f"smart search missing {who}", "/courses/999999/search", who, accept=HTML),
            Case(f"smart search text {who}", "/courses/abc/search", who, accept=HTML),
            Case(f"smart search xhr {who}", "/courses/abc/search", who, accept=HTML, headers=XHR),
            Case(f"smart search ok xhr {who}", f"/courses/{c}/search", who, accept=HTML, headers=XHR),
            Case(f"smart search json {who}", f"/courses/{c}/search", who, accept="application/json"),
        ]
    return out


SETS.update({"files_index": files_index, "notfound": notfound})
