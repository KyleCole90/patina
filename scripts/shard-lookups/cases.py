"""Gate 1 for shard-lookups: every api_find id form on each route family
the shared `api::find` serves, as an authorized user, a refused user and
logged out. Reads only."""
import importlib.util, os, sys
from urllib.parse import quote
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("courses_a_cases", os.path.join(_DIR, "courses-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
sys.modules["courses_a_cases"] = _prev
_spec.loader.exec_module(_prev)
Case = _prev.Case
SETS = {}
HTML = "text/html"


def hexs(s):
    return s.encode().hex()


def plain_forms(n):
    return [str(n), f"0~{n}", f"1~{n}", str(10**13 + n), "9" * 20, "9223372036854775808", f"%20{n}", "-1", "abc"]


def course_forms(s):
    return plain_forms(s["course"]) + [
        "sis_course_id:SL-C", f"hex:sis_course_id:{hexs('SL-C')}", "hex:sis_course_id:zz",
        "sis_integration_id:SL-CI", "lti_context_id:slctx", f"uuid:{s['course_uuid']}",
        "uuid:short", "sis_course_id:nope", "sis_bogus:x", "sis_course_id:",
    ]


def group_forms(s):
    return plain_forms(s["group"]) + ["sis_group_id:SL-G", f"hex:sis_group_id:{hexs('SL-G')}",
                                      "lti_context_id:slgctx", "sis_group_id:nope", "sis_account_id:SL-G"]


def account_forms(s):
    return plain_forms(s["sub"]) + ["self", "sis_account_id:SL-A", f"hex:sis_account_id:{hexs('SL-A')}",
                                    "sis_account_id:nope", "sis_course_id:SL-A"]


def user_forms(s):
    return plain_forms(s["s1_id"]) + [
        "self", "sis_user_id:SL-T", f"hex:sis_user_id:{hexs('SL-T')}", "sis_integration_id:SL-TI",
        "lti_user_id:sl-s1-past", "lti_user_id:sl-s1-lti", "lti_context_id:sl-s1-lti", "lti_1_1_id:sl-s1-lti",
        "lti_1_3_id:sl-s1-13", f"uuid:{s['s1_uuid']}", "sis_user_id:nope", "sis_bogus:x",
    ]


def cases(s, name, tmpl, forms, whos, accept="application/json"):
    out = []
    for f in forms:
        for who in whos:
            out.append(Case(f"{name} {f} {who}", tmpl.format(quote(f, safe="%~:"), **s), who, accept=accept))
    return out


def api(s):
    c = s["course"]
    return (
        cases(s, "course show", "/api/v1/courses/{}", course_forms(s), ["teacher", "outsider", None])
        + cases(s, "course modules", "/api/v1/courses/{}/modules", course_forms(s), ["teacher", "outsider"])
        + cases(s, "course tabs", "/api/v1/courses/{}/tabs", course_forms(s), ["teacher"])
        + cases(s, "account tabs", "/api/v1/accounts/{}/tabs", account_forms(s), ["admin", "teacher", None])
        + cases(s, "account courses", "/api/v1/accounts/{}/courses", account_forms(s), ["admin", "teacher"])
        + cases(s, "group tabs", "/api/v1/groups/{}/tabs", group_forms(s), ["teacher", "outsider", None])
        + cases(s, "course user", "/api/v1/courses/" + str(c) + "/users/{}", user_forms(s), ["teacher", "s1", "outsider"])
        + cases(s, "user tabs", "/api/v1/users/{}/tabs", user_forms(s), ["admin", "s1"])
        + cases(s, "page_views", "/api/v1/users/{}/page_views", user_forms(s), ["admin", "s1", None])
    )


def pages(s):
    return (
        cases(s, "course settings", "/courses/{}/settings", course_forms(s), ["teacher", None], HTML)
        + cases(s, "account groups", "/accounts/{}/groups", account_forms(s), ["admin", "teacher", None], HTML)
        + cases(s, "group show", "/groups/{}", group_forms(s), ["teacher", "outsider"], HTML)
    )


SETS.update({"api": api, "pages": pages})


# One GET route per route-local id helper whose cross-shard guard was removed:
# an id on another shard (or `1~n`) must give Rails' not-found answer.
HELPER_ROUTES = [
    "/api/v1/courses/{c}/quizzes/{X}",
    "/api/v1/courses/{c}/assignments/{X}",
    "/api/v1/courses/{c}/discussion_topics/{X}",
    "/api/v1/courses/{c}/modules/{X}",
    "/api/v1/files/{X}",
    "/api/v1/courses/{c}/pages/{X}",
    "/api/v1/calendar_events/{X}",
    "/api/v1/conversations/{X}",
    "/api/v1/courses/{c}/content_migrations/{X}",
    "/api/v1/courses/{c}/outcome_groups/{X}",
    "/api/v1/courses/{X}/grading_periods",
    "/api/v1/courses/{c}/enrollments/{X}",
    "/api/v1/courses/{c}/course_pacing/{X}",
    "/api/v1/eportfolios/{X}",
    "/api/v1/courses/{c}/external_tools/{X}",
    "/api/v1/accounts/{X}/developer_keys",
    "/api/v1/courses/{X}/features",
    "/api/v1/users/{X}/communication_channels",
    "/api/v1/audit/grade_change/courses/{X}",
    "/api/v1/polls/{X}",
    "/api/v1/accounts/{root}/sis_imports/{X}",
    "/api/v1/courses/{c}/assignments/{a}/submissions/{X}",
    "/api/v1/group_categories/{X}",
    "/api/v1/users/{X}/profile",
    "/api/v1/users/{X}/avatars",
    "/api/v1/courses/{X}/activity_stream",
    "/api/v1/groups/{X}/users",
    "/courses/{c}/quizzes/{X}",
    "/courses/{c}/assignments/{X}",
    "/courses/{c}/discussion_topics/{X}",
    "/courses/{c}/pages/{X}",
    "/courses/{c}/files/{X}",
    "/users/{X}",
]


def helpers(s):
    out = []
    vals = dict(c=s["course"], root=s["root"], a=s["asg_open"])
    for tmpl in HELPER_ROUTES:
        accept = HTML if not tmpl.startswith("/api/") else "application/json"
        for form in ["1~1", "10000000000001", "1~10000000000001", "0~1"]:
            path = tmpl.format(X=form, **vals)
            for who in ["admin", "teacher", None]:
                out.append(Case(f"helper {path} {who}", path, who, accept=accept))
    return out


SETS["helpers"] = helpers
