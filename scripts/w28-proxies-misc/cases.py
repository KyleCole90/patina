"""Use with GATE_CASES=$PWD/rust/scripts/w28-proxies-misc/cases.py
REQUIRE_RUST=1 SLOT=5 rust/scripts/shared-errors/run.sh proxies-misc ../errors2/seed.rb
"""
from cases import Case


def cases(s):
    course = f"/courses/{s['course']}"
    account = f"/accounts/{s['root']}"
    files = f"/groups/{s['group']}/files"
    question = "/assessment_questions/999999/files/999999"
    xhr = {"X-Requested-With": "XMLHttpRequest"}
    string_ids = "application/json+canvas-string-ids"
    oversized = {"padding": "a" * (1 << 20)}
    out = []
    for who in ("teacher", "s1", "outsider", None):
        def add(path, method="GET", accept="text/html", **kwargs):
            name = f"{who} {method} {path}"
            out.append(Case(name, path, who, method, accept, **kwargs))

        add(f"{course}/submissions")
        add(f"{course}/submissions/1")
        add(f"{account}/submissions/1")
        add(f"{account}/submissions/1", "PUT", write=True)
        add(f"{account}/submissions/1?assignment_id=1", "PUT", write=True)
        add("/xsd/nonexistent.xsd")
        add("/xsd/unmatched")
        add("/profile/missing.json")
        add(f"{course}/take/foo.json")
        add(f"{course}/take/foo.html")
        add(course, headers=xhr)
        add("/search/all_courses", headers=xhr)
        add(f"{files}/{s['g_file']}")
        add(f"{files}/{s['g_file']}?fd_cookie_set=1")
        add(f"{files}/999999")
        add("/eportfolios/999999/recent_submissions", accept=string_ids)
        add("/eportfolios/999999/categories/1/pages", accept=string_ids)
        add(f"{course}/calendar_events/999999", "DELETE", form=oversized, write=True)
        add("/api/v1/group_categories/999999/groups", "POST", "application/json", form=oversized, write=True)
        add(f"/eportfolios/{s['ep']}/recent_submissions", accept=string_ids)
        add(f"/eportfolios/{s['ep']}/categories/{s['ep_cat']}/pages", accept=string_ids)
        add(f"/quizzes/quiz_submissions/1/files/{s['c_file']}/download.txt")
        add(f"/quizzes/quiz_submissions/1/files/{s['c_file']}", "DELETE", write=True)
        add(question + "/download.json")
        add(question + "/file_preview")
        add(question, "DELETE", write=True)
    return out


SETS = {"proxies-misc": cases}
