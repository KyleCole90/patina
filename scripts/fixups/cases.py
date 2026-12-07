"""Gate 1 cases for fixups: each Rust bug wave 18 found (a response or DB
write Rails would not produce), with refused and logged-out users. Write
cases get a full DB diff."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


XHR = {"X-Requested-With": "XMLHttpRequest"}
HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def versions_cases(s):
    c = s["course"]
    return [
        Case("page update", f"/api/v1/courses/{c}/pages/{s['page_url']}", "teacher", "PUT",
             form={"wiki_page[body]": "<p>v2</p>"}, write=True),
        Case("assignment update", f"/api/v1/courses/{c}/assignments/{s['asg']}", "teacher", "PUT",
             form={"assignment[name]": "A1 renamed"}, write=True),
        Case("quiz create", f"/api/v1/courses/{c}/quizzes", "teacher", "POST",
             form={"quiz[title]": "QN", "quiz[quiz_type]": "assignment"}, write=True),
    ]


def lti_cases(s):
    c, t = s["course"], s["tool"]
    base = f"/courses/{c}/external_tools/{t}/resource_selection"
    return [
        Case("rs homework unreadable assignment", f"{base}?homework=1&assignment_id={s['unpub']}", "s1",
             accept=HTML, write=True),
        Case("rs homework missing assignment", f"{base}?homework=1&assignment_id=999999", "teacher",
             accept=HTML, write=True),
        Case("rs homework teacher", f"{base}?homework=1&assignment_id={s['asg']}", "teacher", accept=HTML, write=True),
        Case("rs resource_selection teacher", base, "teacher", accept=HTML, write=True),
        Case("rs outsider", base, "outsider", accept=HTML, write=True),
        Case("rs logged out", base, None, accept=HTML, write=True),
    ]


def pics_cases(s):
    return [
        Case("profile_pictures s1", "/profile/profile_pictures", "s1", headers=XHR, write=True),
        Case("profile_pictures s1 plain", "/profile/profile_pictures", "s1", write=True),
        Case("profile_pictures logged out", "/profile/profile_pictures", None, headers=XHR, write=True),
        Case("avatars api s1", "/api/v1/users/self/avatars", "s1", write=True),
        Case("avatars api teacher for s1", f"/api/v1/users/{s['s1_id']}/avatars", "teacher", write=True),
    ]


def disc_cases(s):
    c, g = s["course"], s["group"]
    return [
        Case("ann mark read", f"/api/v1/courses/{c}/discussion_topics/{s['ann']}/read", "s1", "PUT", write=True),
        Case("ann mark unread", f"/api/v1/courses/{c}/discussion_topics/{s['ann']}/read", "s1", "DELETE", write=True),
        Case("ann read_all", f"/api/v1/courses/{c}/discussion_topics/{s['ann']}/read_all", "s1", "PUT", write=True),
        Case("course topics read_all", f"/api/v1/courses/{c}/discussion_topics/read_all", "s1", "PUT", write=True),
        Case("course anns read_all", f"/api/v1/courses/{c}/discussion_topics/read_all?only_announcements=true",
             "s1", "PUT", write=True),
        Case("ann page", f"/courses/{c}/discussion_topics/{s['ann']}", "s1", accept=HTML, write=True),
        Case("group ann page", f"/groups/{g}/discussion_topics/{s['gann']}", "s1", accept=HTML, write=True),
        Case("ann reply", f"/api/v1/courses/{c}/discussion_topics/{s['ann']}/entries", "s1", "POST",
             form={"message": "hi"}, write=True),
        Case("ann mark read outsider", f"/api/v1/courses/{c}/discussion_topics/{s['ann']}/read", "outsider", "PUT",
             write=True),
    ]


def create_cases(s):
    c, g = s["course"], s["group"]
    return [
        Case("page create", f"/api/v1/courses/{c}/pages", "teacher", "POST",
             form={"wiki_page[title]": "Created"}, write=True),
        Case("page update teacher", f"/api/v1/courses/{c}/pages/{s['page_url']}", "teacher", "PUT",
             form={"wiki_page[title]": "Renamed"}, write=True),
        Case("group page create", f"/api/v1/groups/{g}/pages", "s1", "POST",
             form={"wiki_page[title]": "GP"}, write=True),
        Case("page create student", f"/api/v1/courses/{c}/pages", "s1", "POST",
             form={"wiki_page[title]": "No"}, write=True),
        Case("topic create", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST",
             form={"title": "New", "message": "m", "published": "true"}, write=True),
        Case("topic update", f"/api/v1/courses/{c}/discussion_topics/{s['topic']}", "teacher", "PUT",
             form={"title": "T1 renamed"}, write=True),
        Case("group topic create", f"/api/v1/groups/{g}/discussion_topics", "s1", "POST",
             form={"title": "GT", "message": "m"}, write=True),
        Case("announcement create", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST",
             form={"title": "NA", "message": "m", "is_announcement": "true"}, write=True),
    ]


def quiz_cases(s):
    c, q = s["course"], s["quiz"]
    return [
        Case("first question", f"/api/v1/courses/{c}/quizzes/{q}/questions", "teacher", "POST",
             form={"question[question_type]": "essay_question", "question[question_text]": "Why?",
                   "question[points_possible]": "4"}, write=True),
        Case("first question student", f"/api/v1/courses/{c}/quizzes/{q}/questions", "s1", "POST",
             form={"question[question_type]": "essay_question", "question[question_text]": "Why?"}, write=True),
    ]


def outcome_cases(s):
    c, r = s["course"], s["og_root"]
    return [
        Case("subgroup", f"/api/v1/courses/{c}/outcome_groups/{r}/subgroups", "teacher", "POST",
             form={"title": "Sub"}, write=True),
        Case("subgroup student", f"/api/v1/courses/{c}/outcome_groups/{r}/subgroups", "s1", "POST",
             form={"title": "Sub"}, write=True),
    ]


def agroup_cases(s):
    c = s["course"]
    return [
        Case("ag weight", f"/api/v1/courses/{c}/assignment_groups/{s['ag1']}", "teacher", "PUT",
             form={"group_weight": "50"}, write=True),
        Case("ag rules", f"/api/v1/courses/{c}/assignment_groups/{s['ag1']}", "teacher", "PUT",
             form={"rules[drop_lowest]": "1"}, write=True),
        Case("ag name only", f"/api/v1/courses/{c}/assignment_groups/{s['ag1']}", "teacher", "PUT",
             form={"name": "Renamed"}, write=True),
        Case("ag reorder move", f"/courses/{c}/assignment_groups/{s['ag2']}/reorder", "teacher", "POST",
             form={"order": f"{s['asg2']},{s['asg']}"}, headers=XHR, write=True),
        Case("ag destroy move", f"/api/v1/courses/{c}/assignment_groups/{s['ag2']}?move_assignments_to={s['ag1']}",
             "teacher", "DELETE", write=True),
        Case("web ag destroy move", f"/courses/{c}/assignment_groups/{s['ag2']}", "teacher", "DELETE",
             form={"move_assignments_to": str(s["ag1"])}, headers=XHR, write=True),
        Case("ag weight student", f"/api/v1/courses/{c}/assignment_groups/{s['ag1']}", "s1", "PUT",
             form={"group_weight": "50"}, write=True),
        Case("web ag create", f"/courses/{c}/assignment_groups", "teacher", "POST",
             form={"assignment_group[name]": "Web AG"}, headers=XHR, write=True),
        Case("web assignment create", f"/courses/{c}/assignments", "teacher", "POST",
             form={"assignment[title]": "Web A", "assignment[points_possible]": "7",
                   "assignment[submission_types]": "online_text_entry", "assignment[assignment_group_id]": str(s["ag1"])},
             headers=XHR, write=True),
    ]


def gp_cases(s):
    r = s["root"]
    return [
        Case("gp set add term", f"/api/v1/accounts/{r}/grading_period_sets/{s['gp_set']}", "admin", "PATCH",
             form={"grading_period_set[title]": "GP Set", "enrollment_term_ids[]": [str(s["term"]), str(s["term2"])]},
             write=True),
        Case("gp set weighted", f"/api/v1/accounts/{r}/grading_period_sets/{s['gp_set']}", "admin", "PATCH",
             form={"grading_period_set[weighted]": "true", "enrollment_term_ids[]": [str(s["term"])]}, write=True),
        Case("gp set teacher", f"/api/v1/accounts/{r}/grading_period_sets/{s['gp_set']}", "teacher", "PATCH",
             form={"grading_period_set[weighted]": "true"}, write=True),
        Case("gp delete", f"/api/v1/accounts/{r}/grading_periods/{s['gp2']}", "admin", "DELETE", write=True),
        Case("gp delete teacher", f"/api/v1/accounts/{r}/grading_periods/{s['gp2']}", "teacher", "DELETE", write=True),
    ]


def tab_cases(s):
    c = s["course"]
    return [
        Case("nav tool show", f"/courses/{c}/external_tools/{s['nav_tool']}", "teacher", accept=HTML, write=True),
        Case("nav tool show student", f"/courses/{c}/external_tools/{s['nav_tool']}", "s1", accept=HTML, write=True),
        Case("nav tool show outsider", f"/courses/{c}/external_tools/{s['nav_tool']}", "outsider", accept=HTML),
    ]


SETS = {
    "versions": versions_cases,
    "lti": lti_cases,
    "pics": pics_cases,
    "disc": disc_cases,
    "creates": create_cases,
    "quiz": quiz_cases,
    "outcomes": outcome_cases,
    "agroups": agroup_cases,
    "gp": gp_cases,
    "tab": tab_cases,
}
SETS["all"] = lambda s: [c for k in list(SETS) if k != "all" for c in SETS[k](s)]
