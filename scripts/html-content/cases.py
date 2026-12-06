"""Gate 1 cases for html-content: the CanvasSanitize sites (writes that
store sanitized HTML, each with CSS, plain-text and parser edge cases) and
the Stringex/titleize sites (page and eportfolio slugs, nonexistent-page
editors). Write cases get a full DB diff; refused users are included."""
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

BODIES = {
    "css": '<p style="background: url(javascript:x); color: red /* c */ !important; width: calc(100% - 2px)">a &gt; b c</p>'
           '<span style="font-weight:bold;margin:0">w</span>',
    "plain": "plain > text with nbsp and \u0001control",
    "parser": '<pre>\n\nx</pre><template><b>t</b></template><math><mi xlink:href="/x">x</mi></math><div id="a b">i</div>',
    "escapes": "<p style=\"c\\olor: r\\ed; background-image: image('a.png'); x: expression(1)\">esc</p><p style='[unclosed'>u</p>",
}

TITLES = {
    "accents": "Café Crème Brûlée",
    "cjk": "日本語のページ",
    "katakana": "テスト ページ & more?",
    "money": "Q&A: $5.50 @ 50% off...",
    "symbols": "C# / C++ <b>tags</b> &amp; “quotes”",
}


def sanitize_cases(s):
    c, a, og, ogr, o, r = s["course"], s["asg"], s["og"], s["og_root"], s["outcome"], s["root"]
    out = []
    for k, h in BODIES.items():
        out += [
            Case(f"topic {k}", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST",
                 form={"title": k, "message": h, "published": "true"}, write=True),
            Case(f"page body {k}", f"/api/v1/courses/{c}/pages", "teacher", "POST",
                 form={"wiki_page[title]": f"body {k}", "wiki_page[body]": h}, write=True),
            Case(f"event {k}", "/api/v1/calendar_events", "teacher", "POST",
                 form={"calendar_event[context_code]": f"course_{c}", "calendar_event[title]": k,
                       "calendar_event[description]": h, "calendar_event[start_at]": "2026-05-10T10:00:00Z"}, write=True),
            Case(f"assignment {k}", f"/api/v1/courses/{c}/assignments", "teacher", "POST",
                 form={"assignment[name]": k, "assignment[description]": h}, write=True),
            Case(f"subgroup {k}", f"/api/v1/courses/{c}/outcome_groups/{ogr}/subgroups", "teacher", "POST",
                 form={"title": k, "description": h}, write=True),
            Case(f"group update {k}", f"/api/v1/courses/{c}/outcome_groups/{og}", "teacher", "PUT",
                 form={"description": h}, write=True),
            Case(f"new outcome {k}", f"/api/v1/courses/{c}/outcome_groups/{og}/outcomes", "teacher", "POST",
                 form={"title": f"o {k}", "description": h}, write=True),
            Case(f"outcome update {k}", f"/api/v1/outcomes/{o}", "teacher", "PUT", form={"description": h}, write=True),
            Case(f"quiz {k}", f"/api/v1/courses/{c}/quizzes", "teacher", "POST",
                 form={"quiz[title]": k, "quiz[description]": h}, write=True),
            Case(f"essay question {k}", f"/api/v1/courses/{c}/quizzes/{s['quiz']}/questions", "teacher", "POST",
                 form={"question[question_type]": "essay_question", "question[question_text]": h,
                       "question[points_possible]": "1"}, write=True),
            Case(f"answer html {k}", f"/api/v1/courses/{c}/quizzes/{s['quiz']}/questions", "teacher", "POST",
                 form={"question[question_type]": "multiple_choice_question", "question[question_text]": "q",
                       "question[answers][0][id]": "11", "question[answers][0][answer_html]": h, "question[answers][0][answer_weight]": "100",
                       "question[answers][1][id]": "12", "question[answers][1][answer_text]": "no", "question[answers][1][answer_weight]": "0"}, write=True),
            Case(f"submission {k}", f"/api/v1/courses/{c}/assignments/{a}/submissions", "s1", "POST",
                 form={"submission[submission_type]": "online_text_entry", "submission[body]": h}, write=True),
            Case(f"notification {k}", f"/api/v1/accounts/{r}/account_notifications", "admin", "POST",
                 form={"account_notification[subject]": k, "account_notification[message]": h,
                       "account_notification[start_at]": "2026-05-01T00:00:00Z",
                       "account_notification[end_at]": "2026-06-01T00:00:00Z"}, write=True),
            Case(f"syllabus {k}", f"/api/v1/courses/{c}", "teacher", "PUT", form={"course[syllabus_body]": h}, write=True),
            Case(f"ep entry {k}", f"/eportfolios/{s['ep']}/entries", "s1", "POST", headers=XHR,
                 form={"eportfolio_entry[name]": f"e {k}", "eportfolio_entry[eportfolio_category_id]": str(s["cat"]),
                       "section_count": "1", "section_1[section_type]": "rich_text", "section_1[content]": h}, write=True),
        ]
    # refused writers, and the browser-like Accept that Rails reads as HTML
    out += [
        Case("ep entry not xhr", f"/eportfolios/{s['ep']}/entries", "s1", "POST",
             form={"eportfolio_entry[name]": "e nx", "eportfolio_entry[eportfolio_category_id]": str(s["cat"]),
                   "section_count": "1", "section_1[section_type]": "rich_text", "section_1[content]": "<p>x</p>"}, write=True),
        Case("topic outsider", f"/api/v1/courses/{c}/discussion_topics", "outsider", "POST",
             form={"title": "x", "message": BODIES["css"]}, write=True),
        Case("topic logged out", f"/api/v1/courses/{c}/discussion_topics", None, "POST",
             form={"title": "x", "message": BODIES["css"]}, write=True),
        Case("subgroup student", f"/api/v1/courses/{c}/outcome_groups/{ogr}/subgroups", "s1", "POST",
             form={"title": "x", "description": BODIES["css"]}, write=True),
    ]
    return out


def slug_cases(s):
    c, g, url = s["course"], s["group"], s["page_url"]
    out = []
    for k, t in TITLES.items():
        out += [
            Case(f"page create {k}", f"/api/v1/courses/{c}/pages", "teacher", "POST",
                 form={"wiki_page[title]": t, "wiki_page[body]": "<p>b</p>"}, write=True),
            Case(f"page retitle {k}", f"/api/v1/courses/{c}/pages/plain-page", "teacher", "PUT",
                 form={"wiki_page[title]": t}, write=True),
            Case(f"ep category {k}", f"/eportfolios/{s['ep']}/categories", "s1", "POST", headers=XHR,
                 form={"eportfolio_category[name]": t}, write=True),
            Case(f"ep entry name {k}", f"/eportfolios/{s['ep']}/entries", "s1", "POST", headers=XHR,
                 form={"eportfolio_entry[name]": t, "eportfolio_entry[eportfolio_category_id]": str(s["cat"])}, write=True),
        ]
    out += [
        Case("page duplicate", f"/api/v1/courses/{c}/pages/{url}/duplicate", "teacher", "POST", write=True),
        Case("page revert", f"/api/v1/courses/{c}/pages/{url}/revisions/1", "teacher", "POST", write=True),
        Case("page create via url", f"/api/v1/courses/{c}/pages/na%C3%AFve-%C3%BCn%C3%AFcode-page", "teacher", "PUT",
             form={"wiki_page[body]": "<p>n</p>"}, write=True),
        Case("page create via url acronym", f"/api/v1/courses/{c}/pages/csv-oauth2-export", "teacher", "PUT",
             form={"wiki_page[body]": "<p>n</p>"}, write=True),
        Case("page retitle outsider", f"/api/v1/courses/{c}/pages/plain-page", "outsider", "PUT",
             form={"wiki_page[title]": "Café"}, write=True),
        Case("page create logged out", f"/api/v1/courses/{c}/pages", None, "POST",
             form={"wiki_page[title]": "Café"}, write=True),
    ]
    for name, path in [
        ("edit new accented", f"/courses/{c}/pages/caf%C3%A9-cr%C3%A8me-new/edit"),
        ("edit new titleize=0", f"/courses/{c}/pages/Caf%C3%A9+%26+Cr%C3%A8me%3F/edit?titleize=0"),
        ("edit new katakana", f"/courses/{c}/pages/%E3%83%86%E3%82%B9%E3%83%88/edit"),
        ("edit new acronym", f"/courses/{c}/pages/graphql-csv-page/edit"),
        ("show new accented", f"/courses/{c}/pages/caf%C3%A9-new-page"),
        ("show new titleize=0", f"/courses/{c}/pages/%C3%9Cber+Page?titleize=0"),
        ("group edit new accented", f"/groups/{g}/pages/na%C3%AFve-group-page/edit"),
        ("show new katakana", f"/courses/{c}/pages/%E3%83%86%E3%82%B9%E3%83%88%20%E3%83%9A%E3%83%BC%E3%82%B8"),
        ("show new symbols", f"/courses/{c}/pages/Q%26A%3A%20%245.50%20%40%2050%25"),
        ("show new titleize=0 plus", f"/courses/{c}/pages/a%2Bb+c%25d?titleize=0"),
        ("show new titleize=false", f"/courses/{c}/pages/caf%C3%A9?titleize=false"),
        ("group show new accented", f"/groups/{g}/pages/caf%C3%A9-group-new"),
    ]:
        out.append(Case(name, path, "teacher", accept=HTML))
    out.append(Case("show new student", f"/courses/{c}/pages/caf%C3%A9-student", "s1", accept=HTML))
    out.append(Case("edit new outsider", f"/courses/{c}/pages/caf%C3%A9-x/edit", "outsider", accept=HTML))
    out.append(Case("edit new logged out", f"/courses/{c}/pages/caf%C3%A9-x/edit", None, accept=HTML))
    return out


def mt_cases(s):
    out = []
    for k in ("mta", "mtb"):
        out += [
            Case(f"invitation {k}", "/courses", f"invitee_{k}", accept=HTML),
            Case(f"self enroll {k}", f"/enroll/{s[k + '_code']}", None, accept=HTML),
            Case(f"self enroll teacher {k}", f"/enroll/{s[k + '_code']}", "teacher", accept=HTML),
            Case(f"conference {k}", f"/courses/{s[k + '_course']}", "teacher", accept=HTML),
        ]
    return out


SETS = {
    "mt": mt_cases,
    "sanitize": sanitize_cases,
    "slugs": slug_cases,
    "all": lambda s: sanitize_cases(s) + slug_cases(s) + mt_cases(s),
}
