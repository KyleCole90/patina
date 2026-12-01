"""wiki_pages#show_redirect (groups) and #revisions_redirect (courses, groups)."""
DB_QUERIES = ["SELECT string_agg(concat_ws('|', id, title, front_page_url), ',' ORDER BY id) FROM wikis",
              "SELECT count(*) FROM wiki_pages", "SELECT count(*) FROM error_reports"]

def cases(s):
    c1, g1, g2 = s["c1"], s["g1"], s["g2"]
    out = []
    for who in ["teacher_session", "student_session", "outsider_session", "teacher", None]:
        out += [(who, "GET", f"/courses/{c1}/wiki/{s['p1_url']}/revisions", None),
                (who, "GET", f"/courses/{c1}/wiki/{s['p1_url']}/revisions/1", None),
                (who, "GET", f"/groups/{g1}/wiki/{s['gp_url']}", None),
                (who, "GET", f"/groups/{g1}/wiki/{s['gp_url']}/revisions", None),
                (who, "GET", f"/groups/{g1}/wiki/{s['gp_url']}/revisions/7", None)]
    out += [("teacher_session", "GET", f"/courses/{c1}/wiki/{s['p1_id']}/revisions", None),
            ("teacher_session", "GET", f"/groups/{g1}/wiki/{s['gp_id']}", None),
            ("teacher_session", "GET", f"/groups/{g1}/wiki/{s['gp_url']}?titleize=0&module_item_id=5", None),
            ("teacher_session", "GET", f"/groups/{g1}/wiki/no-such-page", None),
            ("teacher_session", "GET", f"/groups/{g1}/wiki/no-such-page/revisions", None),
            ("teacher_session", "GET", f"/courses/{c1}/wiki/no-such-page/revisions", None),
            ("teacher_session", "GET", f"/groups/{g2}/wiki/x", None),
            ("teacher_session", "GET", f"/groups/999999/wiki/x/revisions", None),
            ("teacher_session", "GET", f"/courses/{c1}/wiki/{s['gp_url']}/revisions", None)]
    return out
