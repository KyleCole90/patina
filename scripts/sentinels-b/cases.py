"""Gate 1 case sets for w18 sentinels-b, on the errors2 seed. Every case is a
write case, so the full DB is diffed after each side. Each request runs for
teacher, s1, outsider and logged out, plus XHR."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("errors2_cases", os.path.join(_DIR, "errors2", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
LITE = dict(who=["teacher", "outsider", None], xhr=False)


def each(reqs, **kw):
    return _prev.each(reqs, **{**LITE, **kw})
SETS = {}
JSON = "application/json"


def lti(s):
    c, g, r = s["course"], s["group"], s["root"]
    return each([
        ("GET", f"/courses/{c}/external_tools/999999", None),
        ("GET", f"/courses/{c}/external_tools/999999/finished", None),
        ("GET", f"/groups/{g}/external_tools/999999/finished", None),
        ("GET", f"/accounts/{r}/external_tools/999999/finished", None),
        ("GET", f"/courses/{c}/external_tools/999999/eula_launch", None),
        ("GET", f"/accounts/{r}/external_tools/999999/eula_launch", None),
        ("GET", "/asset_processors/999999/reports/999999/launch", None),
        ("GET", f"/courses/{c}/external_content/success/external_tool_dialog", None),
        ("GET", "/courses/999999/external_content/success/external_tool_dialog", None),
        ("GET", "/courses/abc/external_content/success/external_tool_dialog", None),
        ("PUT", f"/courses/{c}/external_tools/999999", {"external_tool[name]": "x"}),
        ("DELETE", f"/courses/{c}/external_tools/999999", None),
        ("GET", f"/api/v1/accounts/{r}/lti_registrations", None, JSON),
        ("GET", "/api/v1/accounts/999999/lti_registrations", None, JSON),
    ])


def modules(s):
    c = s["course"]
    return each([
        ("GET", f"/courses/{c}/modules/progressions", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain']}/choose", None),
        ("GET", f"/courses/{c}/modules/items/999999/choose", None),
        ("GET", f"/courses/{c}/modules/items/abc/choose", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain_asg']}/edit_mastery_paths", None),
        ("POST", f"/courses/{c}/modules/{s['m_plain']}", {"x": "1"}),
        ("POST", f"/courses/{c}/modules/{s['m_plain']}", {"_method": "bogus"}),
        ("POST", f"/courses/{c}/modules/items/{s['t_plain']}", {"x": "1"}),
        ("POST", f"/api/v1/courses/{c}/modules/{s['m_plain']}/items/{s['t_plain']}/done", {"x": "1"}, JSON),
    ])


def outcomes(s):
    c, r = s["course"], s["root"]
    return each([
        ("GET", f"/courses/{c}/rubrics", None),
        ("GET", f"/courses/{c}/rubrics/{s['rubric']}", None),
        ("GET", f"/accounts/{r}/rubrics", None),
        ("GET", f"/courses/{c}/outcomes/users/{s['s1_id']}", None),
        ("GET", f"/accounts/{r}/outcomes/users/{s['s1_id']}", None),
        ("POST", f"/courses/{c}/rubrics/{s['rubric']}", {"x": "1"}),
        ("POST", f"/accounts/{r}/rubrics/{s['rubric']}", {"x": "1"}),
        ("POST", f"/users/{s['s1_id']}/rubrics/{s['rubric']}", {"x": "1"}),
        ("POST", f"/users/{s['s1_id']}/rubrics/{s['rubric']}", {"_method": "delete"}),
        ("GET", "/rubrics", None),
        ("GET", f"/courses/{c}/content_exports", None),
        ("GET", f"/courses/{c}/content_migrations", None),
        ("GET", f"/courses/{c}/course_pacing", None),
        ("GET", "/microfrontends/release_tag_override", None),
        ("POST", "/microfrontends/release_tag_override", {"x": "1"}),
        ("POST", f"/api/v1/courses/{c}/pages/plain-page", {"x": "1"}, JSON),
    ])


def tail(s):
    c, r, a = s["course"], s["root"], s["asg_open"]
    return each([
        ("POST", f"/courses/{c}/quizzes/{s['q_open']}", {"x": "1"}),
        ("POST", f"/courses/{c}/quizzes/{s['q_open']}", {"_method": "bogus"}),
        ("POST", f"/courses/{c}/question_banks/999999", {"x": "1"}),
        ("GET", f"/courses/{c}/quizzes/{s['q_open']}/managed_quiz_data", None),
        ("GET", "/api/v1/release_notes", None, JSON),
        ("GET", "/jobs", None),
        ("GET", f"/accounts/{r}/sis_imports", None),
        ("POST", f"/courses/{c}/assignments/{a}/submissions/{s['s1_id']}", {"x": "1"}),
        ("GET", f"/courses/{c}/assignments/{a}/submissions", None),
        ("POST", "/submission_comments/999999", {"x": "1"}),
        ("POST", "/profile", {"x": "1"}),
        ("POST", f"/api/v1/users/{s['s1_id']}", {"x": "1"}, JSON),
        ("POST", f"/api/v1/users/{s['s1_id']}/settings", {"x": "1"}, JSON),
        ("POST", f"/images/users/{s['s1_id']}", {"x": "1"}),
        ("GET", "/profile/profile_pictures", None),
        ("GET", f"/users/{s['s1_id']}/masquerade", None),
        ("GET", "/conversations", None),
    ])


def lti_fix(s):
    """The refusals whose cache headers gate 1 caught, rerun after the fix."""
    c, g, r = s["course"], s["group"], s["root"]
    return each([
        ("GET", f"/courses/{c}/external_tools/999999", None),
        ("GET", f"/courses/{c}/external_tools/999999/finished", None),
        ("GET", f"/groups/{g}/external_tools/999999/finished", None),
        ("GET", f"/api/v1/accounts/{r}/lti_registrations", None, JSON),
    ], who=["outsider", "s1"])


SETS.update(lti=lti, modules=modules, outcomes=outcomes, tail=tail, lti_fix=lti_fix)


def _doc(path, const):
    """A GraphQL document constant from the port, so the request hashes the same."""
    import re
    src = open(os.path.join(_DIR, "..", "crates", "web", "src", "routes", "graphql", path)).read()
    return re.search(r'const ' + const + r': &str = r#"(.*?)"#;', src, re.S).group(1)


def graphql(s):
    doc = _doc("ops_modules.rs", "DOC_REORDER_MODULE_ITEMS")
    out = []
    for w in ["teacher", "s1", "outsider", None]:
        for name, variables in [("missing", {}), ("null", {"input": None})]:
            out.append(Case(f"gql ReorderModuleItems {name} {w}", "/api/graphql", w, "POST", accept=JSON, write=True,
                            json_body={"operationName": "ReorderModuleItems", "query": doc, "variables": variables}))
    return out


SETS["graphql"] = graphql


def exports_fix(s):
    """content_exports' 401 keeps Rack's no-cache, rerun after the fix."""
    return each([("GET", f"/courses/{s['course']}/content_exports", None)], who=["outsider"])


SETS["exports_fix"] = exports_fix


def _doc_any(path, const):
    """Like _doc, also following include_str!."""
    import re
    gdir = os.path.join(_DIR, "..", "crates", "web", "src", "routes", "graphql")
    src = open(os.path.join(gdir, path)).read()
    m = re.search(r'const ' + const + r': &str = include_str!\("([^"]+)"\);', src)
    if m:
        return open(os.path.join(gdir, os.path.dirname(path), m.group(1))).read()
    return _doc(path, const)


def _op(doc):
    import re
    return re.search(r'(?:query|mutation)\s+(\w+)', doc).group(1)


def graphql2(s):
    """Missing-input variable errors on a sample of the touched mutations, and
    GetStudentAssignment's hidePoints with restrict quantitative data on
    (run with seed_rqd.rb)."""
    out = []
    for path, const in [("ops_w12_inbox.rs", "DOC_CREATE_CONVERSATION"), ("ops_w12_inbox.rs", "DOC_ADD_MESSAGE"),
                        ("ops_w12_writes.rs", "DOC_SET_OVERRIDE_SCORE"),
                        ("ops_wave6.rs", "DOC_CREATE_COMMENT_BANK_ITEM_PLAIN"),
                        ("ops_wave6.rs", "DOC_UPDATE_LEARNER_DASHBOARD_TAB_PLAIN"),
                        ("ops_w13.rs", "DOC_SUBSCRIBE_APOLLO")]:
        doc = _doc_any(path, const)
        op = _op(doc)
        for w in ["teacher", None]:
            out.append(Case(f"gql {op} missing {w}", "/api/graphql", w, "POST", accept=JSON, write=True,
                            json_body={"operationName": op, "query": doc, "variables": {}}))
    doc = _doc_any("ops_reads.rs", "DOC_GET_STUDENT_ASSIGNMENT")
    for w in ["s1", "teacher", "outsider"]:
        out.append(Case(f"gql GetStudentAssignment rqd {w}", "/api/graphql", w, "POST", accept=JSON, write=True,
                        json_body={"operationName": "GetStudentAssignment", "query": doc,
                                   "variables": {"assignmentLid": str(s["asg_open"]), "submissionID": str(s["sub_open_s1"])}}))
    return out


SETS["graphql2"] = graphql2
