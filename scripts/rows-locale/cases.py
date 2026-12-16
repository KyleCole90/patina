"""Gate 1 cases for w17 rows-locale. `rows` sets: a missing context row
(now Rails' RecordNotFound 404 from Rust). `locale` set: the API actions
whose English-only guards now share `api::locale::english`, under each
source `infer_locale` reads; write cases so the full DB diff covers the
`browser_locale` saves."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
USERS = "SELECT id, locale, browser_locale FROM users ORDER BY id"


def rows(s):
    out = []
    for who in ["t", "s", None]:
        for p in ["/courses/999999/assignments", "/courses/999999", "/courses/999999/pages",
                  "/courses/999999/discussion_topics", "/courses/999999/quizzes/1", "/courses/999999/files",
                  "/accounts/999999", "/courses/999999/grading_standards"]:
            out.append(Case(f"nf {p} {who}", p, who, accept=HTML))
        out.append(Case(f"nf xhr /courses/999999/assignments {who}", "/courses/999999/assignments", who,
                        accept="application/json", headers={"X-Requested-With": "XMLHttpRequest"}))
    # the same pages on a real course stay as they were
    for p in ["/courses/{c}/assignments", "/courses/{c}/pages", "/courses/{c}/quizzes", "/"]:
        out.append(Case(f"ok {p} t", p.format(c=s["c"]), "t", accept=HTML))
    return out


def api_paths(s, c, root):
    m, sec = s[f"m_{c}"], s[f"sec_{c}"]
    return [
        f"/api/v1/courses/{c}",
        f"/api/v1/courses/{c}/sections/{sec}",
        f"/api/v1/courses/{c}/group_categories",
        f"/api/v1/courses/{c}/modules/{m}/items",
        f"/api/v1/courses/{c}/pages",
        f"/api/v1/courses/{c}/pace_contexts?type=course",
        f"/api/v1/courses/{c}/tabs",
        f"/api/v1/accounts/{root}/roles",
        f"/api/v1/accounts/{root}/terms",
        "/api/v1/conversations",
        "/api/v1/conversations/unread_count",
        "/api/v1/search/recipients",
        "/api/v1/users/self",
        "/api/v1/users/self/profile",
    ]


def locale(s):
    out = []
    variants = [
        # (label, who, course key, root key, Accept-Language)
        ("plain", "t", "c", "root", "en-US,en;q=0.9"),
        ("no-header", "t", "c", "root", None),
        ("browser-es", "t", "c", "root", "es"),
        ("browser-is-en", "t", "c", "root", "is,en;q=0.5"),
        ("user-en", "t_en", "c", "root", "es"),
        ("user-es", "t_es", "c", "root", "en"),
        ("course-en", "t", "c_en", "root", "en"),
        ("course-en-browser-es", "t", "c_en", "root", "es"),
        ("course-is", "t", "c_is", "root", "en"),
        ("root-en", "t2", "c2", "root_en", "es"),
        ("anon", None, "c", "root", "es"),
    ]
    for label, who, ck, rk, lang in variants:
        h = {"X-Canvas-Test-Domain-Root-Account": str(s[rk])}
        if lang:
            h["Accept-Language"] = lang
        for p in api_paths(s, s[ck], s[rk]):
            out.append(Case(f"{label} {p}", p, who, headers=dict(h), write=True, rows=USERS))
    return out


def user_writes(s):
    """Saving a user's `locale`: any available one, now in Rust too."""
    out = []
    for loc in ["es", "en", "", "is", "xx"]:
        for lang in ["en", "es"]:
            h = {"Accept-Language": lang}
            out.append(Case(f"users#update {loc!r} {lang}", "/api/v1/users/self", "t", method="PUT",
                            form={"user[locale]": loc}, headers=h, write=True, rows=USERS))
            out.append(Case(f"profile#update {loc!r} {lang}", "/profile", "t", method="PUT",
                            form={"user[locale]": loc}, headers=dict(h, **{"X-Requested-With": "XMLHttpRequest"}),
                            write=True, rows=USERS))
            out.append(Case(f"users#create {loc!r} {lang}", f"/api/v1/accounts/{s['root']}/users", "a", method="POST",
                            form={"user[name]": "New", "user[locale]": loc,
                                  "pseudonym[unique_id]": "new@example.com"},
                            headers=h, write=True, rows=USERS))
    # someone else's and logged out
    out.append(Case("users#update other", f"/api/v1/users/{s['t_en_id']}", "t", method="PUT",
                    form={"user[locale]": "es"}, write=True, rows=USERS))
    out.append(Case("users#update anon", "/api/v1/users/self", None, method="PUT",
                    form={"user[locale]": "es"}, write=True, rows=USERS))
    return out


SETS = {"rows": rows, "locale": locale, "user_writes": user_writes}


def localized(s):
    course = f"/api/v1/courses/{s['c']}"
    account = f"/api/v1/accounts/{s['root']}"
    out = []
    for path in api_paths(s, s["c"], s["root"]) + [
        "/api/v1/dashboard/dashboard_cards", "/api/v1/users/self/tabs",
        "/help_links", f"{account}/help_links",
        f"{account}/tabs", f"{course}/settings", f"{course}?include[]=tabs&include[]=term",
        f"/api/v1/courses/{s['c_is']}/tabs", f"/api/v1/courses/{s['c_en']}/tabs",
    ]:
        out.append(Case(f"user-es {path}", path, "t_es", write=True))
    for path in ["/dashboard-sidebar", "/dashboard/stream_items"]:
        out.append(Case(f"user-es {path}", path, "t_es", accept=HTML, write=True))
    out.extend([
        Case("admin-es account tabs", f"{account}/tabs", "a", write=True),
        Case("root-fr course tabs", f"/api/v1/courses/{s['c2']}/tabs", "t2",
             headers={"X-Canvas-Test-Domain-Root-Account": str(s["root_en"])}, write=True),
        Case("user-es module fragment", f"/courses/{s['c']}/modules/{s['m_' + str(s['c'])]}/module_html",
             "t_es", accept=HTML, write=True),
        Case("user-es delete default pace", f"{course}/course_pacing/{s['pace']}", "t_es", "DELETE", write=True),
    ])
    for who in ["t_es", "s", None]:
        out.append(Case(f"late policy {who}", f"{course}/late_policy", who, "POST",
                        headers={"Accept-Language": "es"}, write=True,
                        json_body={"late_policy": {"late_submission_deduction": 105,
                                                   "late_submission_interval": "invalid"}}))
        out.append(Case(f"account tabs {who}", f"{account}/tabs", who,
                        headers={"Accept-Language": "es"}, write=True))
    return out


SETS["localized"] = localized


def normalize_body(name, body):
    """Compare module partials by tags, attributes and visible text.

    ERB adds layout whitespace and HTML comments between elements.
    """
    if name != "user-es module fragment":
        return body
    from html.parser import HTMLParser

    events = []

    class Fragment(HTMLParser):
        def handle_starttag(self, tag, attrs):
            events.append((tag, attrs))

        def handle_endtag(self, tag):
            events.append(("/", tag))

        def handle_data(self, data):
            if data.strip():
                events.append(("text", data.strip()))

    parser = Fragment()
    parser.feed(body)
    parser.close()
    return repr(events)
