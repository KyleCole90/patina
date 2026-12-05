"""Gate 1 case sets for errors2 (on top of shared-errors'). Every case is a
write case, so the full DB is diffed after each side. Every set has
authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("shared_errors_cases", os.path.join(_DIR, "shared-errors", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
XHR = {"X-Requested-With": "XMLHttpRequest"}
XHR_ACCEPT = "application/json, text/javascript, */*; q=0.01"
HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
WHO = ["teacher", "s1", "outsider", None]


def each(reqs, who=WHO, xhr=True, api_token=False):
    """`reqs`: (method, path, form). One case per user, an XHR one for s1,
    and one with the no-pseudonym user's token when `api_token`."""
    out = []
    for method, path, form, *rest in reqs:
        accept = rest[0] if rest else (HTML if not path.startswith("/api/") else "application/json")
        for w in who:
            out.append(Case(f"{method} {path} {w}", path, w, method, accept=accept, form=form, write=True))
        if xhr:
            out.append(Case(f"{method} {path} s1 xhr", path, "s1", method, accept=XHR_ACCEPT, headers=XHR, form=form, write=True))
            out.append(Case(f"{method} {path} none xhr", path, None, method, accept=XHR_ACCEPT, headers=XHR, form=form, write=True))
    return out


def with_token(s, reqs):
    out = []
    for method, path, form, *rest in reqs:
        accept = rest[0] if rest else "application/json"
        out.append(Case(f"{method} {path} nopseudo token", path, None, method, accept=accept, form=form, write=True,
                        headers={"Authorization": f"Bearer {s['np_token']}"}))
    return out


def bugs(s):
    """The two named bugs: page_views HTML and item_redirect."""
    c = s["course"]
    reqs = [
        ("GET", f"/users/{s['s1_id']}/page_views", None),
        ("GET", f"/users/{s['teacher_id']}/page_views", None),
        ("GET", f"/users/999999/page_views", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain']}", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain_asg']}", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_gated']}", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_quiz']}", None),
        ("GET", f"/courses/{c}/modules/items/999999", None),
        ("GET", f"/courses/999999/modules/items/{s['t_plain']}", None),
    ]
    return each(reqs)


SETS["bugs"] = bugs


def areas(s):
    """Converted 404 / login sites: outcomes, rubric associations,
    eportfolios, page comments, courses enrollments, folders, peer reviews."""
    c, r, o, og = s["course"], s["root"], s["outcome"], s["og"]
    ep, cat, ent, ra = s["ep"], s["ep_cat"], s["ep_entry"], s["rassoc"]
    reqs = [
        ("GET", f"/courses/{c}/outcomes/999999", None),
        ("GET", f"/courses/{c}/outcomes/{o}", None),
        ("GET", f"/courses/999999/outcomes/{o}", None),
        ("GET", f"/accounts/{r}/outcomes/999999", None),
        ("GET", f"/courses/{c}/outcomes/users/999999", None),
        ("GET", f"/courses/{c}/outcomes/999999/results", None),
        ("GET", f"/courses/{c}/outcomes/{o}/results/999999", None),
        ("GET", f"/courses/{c}/outcomes/999999/alignments/1", None),
        ("PUT", f"/courses/{c}/outcomes/999999", {"learning_outcome[title]": "x"}),
        ("DELETE", f"/courses/{c}/outcomes/999999", None),
        ("POST", f"/courses/{c}/outcomes/999999/alignments", {"asset_string": f"assignment_{s['asg_open']}"}),
        ("PUT", f"/courses/{c}/outcome_groups/999999", {"learning_outcome_group[title]": "x"}),
        ("DELETE", f"/courses/{c}/outcome_groups/999999", None),
        ("PUT", f"/courses/{c}/outcome_groups/{og}", {"learning_outcome_group[title]": "x"}),
        ("PUT", f"/courses/{c}/rubric_associations/999999", {"rubric_association[title]": "x"}),
        ("DELETE", f"/courses/{c}/rubric_associations/999999", None),
        ("DELETE", f"/courses/{c}/rubric_associations/{ra}", None),
        ("POST", f"/courses/{c}/rubric_associations", {"rubric_id": "999999", "rubric_association[association_type]": "Course", "rubric_association[association_id]": str(c)}),
        ("GET", f"/eportfolios/999999", None),
        ("GET", f"/eportfolios/{ep}", None),
        ("GET", f"/eportfolios/{ep}/categories/999999", None),
        ("GET", f"/eportfolios/{ep}/entries/999999", None),
        ("GET", f"/eportfolios/{ep}/Nope", None),
        ("GET", f"/eportfolios/{ep}/Cat/Nope", None),
        ("GET", f"/eportfolios/{ep}/entries/{ent}/submissions/999999", None),
        ("PUT", f"/eportfolios/{ep}/categories/999999", {"eportfolio_category[name]": "x"}),
        ("DELETE", f"/eportfolios/{ep}/entries/999999", None),
        ("POST", f"/eportfolios/{ep}/reorder_categories", {"order": "1"}),
        ("POST", f"/eportfolios/{ep}/999999/reorder_entries", {"order": "1"}),
        ("POST", f"/eportfolios/{ep}/entries/999999/comments", {"page_comment[message]": "x"}),
        ("POST", f"/eportfolios/999999/entries/{ent}/comments", {"page_comment[message]": "x"}),
        ("GET", f"/dashboard/eportfolios", None),
        ("POST", f"/courses/{c}/move_enrollment/999999", {"course_section_id": "1"}),
        ("POST", f"/courses/{c}/link_enrollment", {"enrollment_id": "999999", "student_id": str(s["s1_id"])}),
        ("GET", f"/courses/999999/folders", None),
        ("PUT", f"/courses/{c}/folders/999999", {"folder[name]": "x"}),
        ("DELETE", f"/courses/{c}/folders/999999", None),
        ("POST", f"/courses/{c}/folders", {"folder[name]": "x", "folder[parent_folder_id]": "999999"}),
        ("GET", f"/courses/{c}/assignments/{s['asg_open']}/peer_reviews?page=99", None),
    ]
    return each(reqs)


def api(s):
    """Folio::InvalidPage and the API 401 / login shapes."""
    c = s["course"]
    reqs = [
        ("GET", f"/api/v1/courses/{c}/modules?page=0", None),
        ("GET", f"/api/v1/courses/{c}/modules?page=abc", None),
        ("GET", f"/api/v1/courses/{c}/sections?page=0", None),
        ("GET", f"/api/v1/courses/{c}/assignments?page=0", None),
        ("GET", f"/api/v1/conversations?page=0", None),
        ("GET", f"/api/v1/courses/999999/modules", None),
        ("GET", f"/api/v1/users/{s['s1_id']}/page_views", None),
        ("GET", f"/api/v1/users/999999/page_views", None),
        ("GET", f"/courses/{c}/outcomes/999999", None, "application/json"),
    ]
    return each(reqs, xhr=False) + with_token(s, reqs)


SETS["areas"] = areas
SETS["api"] = api


def more(s):
    """Second batch: no-route POSTs, discussions, calendar, users,
    accounts, gradebook, context pages, communication channels."""
    c, g, r, a = s["course"], s["group"], s["root"], s["asg_open"]
    ep, ent = s["ep"], s["ep_entry"]
    reqs = [
        # POST with no `_method`: the router's 404
        ("POST", f"/courses/{c}/assignment_groups/1", {"x": "1"}),
        ("POST", f"/api/v1/calendar_events/1", {"x": "1"}),
        ("POST", f"/api/v1/planner_notes/1", {"x": "1"}),
        ("POST", f"/eportfolios/{ep}", {"x": "1"}),
        ("POST", f"/eportfolios/{ep}/entries/{ent}", {"_method": "bogus"}),
        ("POST", f"/api/v1/folders/{s['c_root']}", {"x": "1"}),
        ("POST", f"/api/v1/groups/{g}", {"x": "1"}),
        ("POST", f"/page_views/abc", {"x": "1"}),
        ("POST", f"/dashboard/ignore_stream_item/1", {"x": "1"}),
        # discussions
        ("GET", f"/courses/{c}/discussion_entries/999999", None),
        ("GET", f"/courses/999999/discussion_entries/{s['entry']}", None),
        ("PUT", f"/courses/{c}/discussion_entries/999999", {"discussion_entry[message]": "x"}),
        ("POST", f"/courses/{c}/discussion_entries", {"discussion_entry[discussion_topic_id]": "999999", "discussion_entry[message]": "x"}),
        ("DELETE", f"/courses/999999/discussion_topics/{s['topic']}", None),
        # calendar
        ("PUT", f"/courses/{c}/calendar_events/999999", {"calendar_event[title]": "x"}),
        ("DELETE", f"/courses/{c}/calendar_events/999999", None),
        ("DELETE", f"/courses/999999/calendar_events/1", None),
        ("GET", f"/appointment_groups/999999", None),
        # users
        ("DELETE", f"/dashboard/account_notifications/999999", None),
        ("DELETE", f"/profile/user_services/999999", None),
        ("GET", f"/users/999999/admin_merge", None),
        ("GET", f"/users/999999/admin_split", None),
        ("DELETE", f"/communication_channels/999999", None),
        # accounts and auth
        ("POST", f"/accounts/999999/account_notifications", {"account_notification[subject]": "x"}),
        ("DELETE", f"/accounts/999999/account_notifications/1", None),
        ("PUT", f"/accounts/999999", {"account[name]": "x"}),
        ("GET", f"/accounts/999999/authentication_providers", None),
        ("GET", f"/accounts/999999/test_ldap_connections", None),
        # gradebook, modules, context pages, quizzes
        ("GET", f"/courses/{c}/gradebook/submissions_upload/999999", None),
        ("GET", f"/courses/999999/grading_rubrics", None),
        ("GET", f"/courses/{c}/modules/items/999999/choose", None),
        ("GET", f"/courses/{c}/users/999999/usage", None),
        ("POST", f"/courses/{c}/undelete/group_category_999999", None),
        ("POST", f"/courses/999999/undelete/group_category_1", None),
        ("POST", f"/courses/{c}/quizzes/999999/submissions", None),
        ("GET", f"/api/v1/files/999999/public_url", None),
        ("GET", f"/files/999999/public_url", None),
    ]
    return each(reqs)


SETS["more"] = more
