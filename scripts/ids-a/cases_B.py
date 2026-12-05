# ids-a group B: quizzes, outcomes_rubrics, grading_config, accessibility.
# `cases`, `odd_forms`, `Case`, `SETS`, `HTML` come from cases.py.
from urllib.parse import quote

WHO = ["teacher", "outsider", None]


def course_forms(s):
    c = s["course"]
    return odd_forms(c) + [str(c), f"sis_course_id:SL-C", "sis_course_id:nope", f"uuid:{s['course_uuid']}"]


def account_forms(s):
    a = s["sub"]
    return odd_forms(a) + [str(a), "self", "sis_account_id:SL-A", "sis_account_id:nope"]


def user_forms(s):
    u = s["teacher_id"]
    return odd_forms(u) + [str(u), "self", "sis_user_id:SL-T", "sis_user_id:nope"]


def quiz_pages(s):
    c, q = s["course"], s["q_open"]
    forms = odd_forms(q) + [str(q), f"00{q}"]
    out = []
    for name, tail in [
        ("quiz show", ""), ("quiz edit", "/edit"), ("quiz statistics", "/statistics"),
        ("quiz moderate", "/moderate"), ("quiz history", "/history"), ("quiz read_only", "/read_only"),
        ("quiz submission_html", "/submission_html"), ("quiz submission_versions", "/submission_versions"),
        ("quiz take", "/take"), ("quiz managed_quiz_data", "/managed_quiz_data"),
    ]:
        out += cases(name, f"/courses/{c}/quizzes/{{X}}{tail}", forms, WHO + ["s1"], accept=HTML)
    out += cases("quiz take question", f"/courses/{c}/quizzes/{q}/take/questions/{{X}}",
                 ["abc", "0", "5abc", "1.json", "1.xml"], ["s1", "teacher"], accept=HTML)
    out += cases("quiz events log", f"/courses/{c}/quizzes/{q}/submissions/{{X}}/log",
                 ["self", "abc", "0", "1abc", "0~1", "1~1", "-1"], WHO + ["s1"], accept=HTML)
    out += cases("quiz lockdown", f"/courses/{{X}}/quizzes/{q}/lockdown_browser_required",
                 course_forms(s), WHO, accept=HTML)
    return out


def quiz_misc(s):
    c, q, a = s["course"], s["q_open"], s["asg_open"]
    out = []
    out += cases("nq launch", f"/courses/{c}/assignments/{{X}}/launch", odd_forms(a) + [str(a)], WHO, accept=HTML)
    out += cases("nq course banks", "/courses/{X}/banks", course_forms(s), WHO, accept=HTML)
    out += cases("nq account banks", "/accounts/{X}/banks", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("qb course index", "/courses/{X}/question_banks", course_forms(s), WHO, accept=HTML)
    out += cases("qb account index", "/accounts/{X}/question_banks", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("qb show", f"/courses/{c}/question_banks/{{X}}", odd_forms(1), WHO, accept=HTML)
    for form in [str(q), f"{q}abc", f" {q}", "abc", f"0~{q}", f"1~{q}", ""]:
        out.append(Case(f"quiz overrides {form!r}",
                        f"/api/v1/courses/{c}/quizzes/assignment_overrides"
                        f"?quiz_assignment_overrides[][quiz_ids][]={quote(form)}", "teacher"))
        out.append(Case(f"quiz overrides scalar {form!r}",
                        f"/api/v1/courses/{c}/quizzes/assignment_overrides"
                        f"?quiz_assignment_overrides[][quiz_ids]={quote(form)}", "teacher"))
    return out


def outcomes(s):
    c, a, t = s["course"], s["sub"], s["teacher_id"]
    out = []
    out += cases("course outcomes", "/courses/{X}/outcomes", course_forms(s), WHO, accept=HTML)
    out += cases("course rubrics", "/courses/{X}/rubrics", course_forms(s), WHO, accept=HTML)
    out += cases("course rubric show", f"/courses/{c}/rubrics/{{X}}", odd_forms(1) + ["+1", "007"], WHO, accept=HTML)
    out += cases("account rubrics", "/accounts/{X}/rubrics", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("account rubric show", f"/accounts/{a}/rubrics/{{X}}", odd_forms(1) + ["+1"], ["admin"], accept=HTML)
    out += cases("user rubrics", "/users/{X}/rubrics", user_forms(s), ["teacher", "s1", None], accept=HTML)
    out += cases("user rubric show", f"/users/{t}/rubrics/{{X}}", odd_forms(1) + ["+1"], ["teacher"], accept=HTML)
    out += cases("course outcome show", f"/courses/{c}/outcomes/{{X}}", odd_forms(1), WHO, accept=HTML)
    out += cases("course outcome show ctx", "/courses/{X}/outcomes/1", course_forms(s), ["teacher", None], accept=HTML)
    out += cases("course user outcomes", f"/courses/{c}/outcomes/users/{{X}}",
                 odd_forms(s["s1_id"]) + [str(s["s1_id"])], WHO, accept=HTML)
    out += cases("account outcome show", f"/accounts/{a}/outcomes/{{X}}", odd_forms(1), ["admin", "outsider"], accept=HTML)
    out += cases("account user outcomes", f"/accounts/{a}/outcomes/users/{{X}}",
                 odd_forms(s["s1_id"]) + [str(s["s1_id"])], ["admin", "outsider"], accept=HTML)
    out += cases("user outcomes", "/users/{X}/outcomes", user_forms(s), ["teacher", None], accept=HTML)
    return out


def grading(s):
    c, a = s["course"], s["sub"]
    out = []
    out += cases("grading periods ctx", "/api/v1/courses/{X}/grading_periods", course_forms(s), WHO)
    out += cases("grading period show", f"/api/v1/courses/{c}/grading_periods/{{X}}", odd_forms(1) + ["1.json"], WHO)
    out += cases("course standards page", "/courses/{X}/grading_standards", course_forms(s), WHO, accept=HTML)
    out += cases("account standards page", "/accounts/{X}/grading_standards", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("account grading settings", "/accounts/{X}/grading_settings", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("course standards api", "/api/v1/courses/{X}/grading_standards", course_forms(s), WHO)
    out += cases("course standard show", f"/api/v1/courses/{c}/grading_standards/{{X}}", odd_forms(1) + ["1.json"], WHO)
    out += cases("course schemes assignment", f"/courses/{c}/grading_schemes?assignment_id={{X}}",
                 odd_forms(s["asg_open"]) + [str(s["asg_open"])], ["teacher"])
    out += cases("blank submission", "/courses/{X}/gradebook/blank_submission", course_forms(s), WHO, accept=HTML)
    out += cases("gradebook settings ctx", "/api/v1/courses/{X}/gradebook_filters", course_forms(s), WHO)
    return out


def accessibility(s):
    c = s["course"]
    out = []
    out += cases("a11y account page", "/accounts/{X}/accessibility", account_forms(s), ["admin", "outsider", None], accept=HTML)
    out += cases("a11y account summary", "/api/v1/accounts/{X}/accessibility_issue_summary", account_forms(s), ["admin", "outsider", None])
    out += cases("a11y summary term", "/api/v1/accounts/self/accessibility_issue_summary?enrollment_term_id={X}",
                 odd_forms(1) + ["1"], ["admin"])
    out += cases("a11y preview", "/courses/{X}/accessibility/preview?issue_id=1", course_forms(s), ["teacher"])
    out += cases("a11y preview issue", f"/courses/{c}/accessibility/preview?issue_id={{X}}", odd_forms(1), ["teacher"])
    return out


def quiz_new_writes(s):
    c = s["course"]
    rows = lambda s: f"SELECT title, assignment_group_id, workflow_state FROM quizzes WHERE context_id = {s['course']} ORDER BY id"
    return [Case(f"quiz new group {f!r}", f"/courses/{c}/quizzes/new?assignment_group_id={f}", "teacher",
                 accept=HTML, write=True, rows=rows)
            for f in ["abc", "12abc", "0~5", "-3", "%2012"]]


SETS["B"] = lambda s: quiz_pages(s) + quiz_misc(s) + outcomes(s) + grading(s) + accessibility(s) + quiz_new_writes(s)
