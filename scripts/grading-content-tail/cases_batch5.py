"""Batch 5: eportfolios reorder/feed/entry/attachment, /dashboard/data_exports, /users/:id/page_views:
- POST /eportfolios/:eportfolio_id/:eportfolio_category_id/reorder_entries
- POST /eportfolios/:eportfolio_id/reorder_categories
- GET  /feeds/eportfolios/:eportfolio_id.:format
- GET  /eportfolios/:eportfolio_id/entries/:entry_id/files/:attachment_id
- GET  /eportfolios/:eportfolio_id/entries/:id
- GET  /dashboard/data_exports
- GET  /users/:user_id/page_views (.csv, .json, HTML)
"""

DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, position), ',' ORDER BY id) FROM eportfolio_categories",
    "SELECT string_agg(concat_ws('|', id, position), ',' ORDER BY id) FROM eportfolio_entries",
    "SELECT count(*) FROM error_reports",
]

JSON_HDR = {"Accept": "application/json"}

def cases(s):
    ep, ep_pub = s["ep"], s["ep_pub"]
    ep_uuid = s["ep_uuid"]
    cat1, cat2 = s["ep_cat1"], s["ep_cat2"]
    ent1, ent2 = s["ep_ent1"], s["ep_ent2"]
    att_uuid = s["ep_att_uuid"]
    stu, teach = s["student_id"], s["teacher_id"]
    out = []

    # 1. reorder_categories & reorder_entries
    for who in [None, "student", "outsider_session", "teacher_session", "student_session"]:
        out += [
            (who, "POST", f"/eportfolios/{ep}/reorder_categories", [("order", f"{cat2},{cat1}")]),
            (who, "POST", f"/eportfolios/{ep}/{cat1}/reorder_entries", [("order", f"{ent2},{ent1}")]),
        ]

    # 2. public_feed (Atom XML): public, private without verifier, private with verifier
    out += [
        (None, "GET", f"/feeds/eportfolios/{ep_pub}.atom", None),
        (None, "GET", f"/feeds/eportfolios/{ep}.atom", None),
        (None, "GET", f"/feeds/eportfolios/{ep}.atom?verifier={ep_uuid}", None),
        ("student_session", "GET", f"/feeds/eportfolios/{ep}.atom?verifier={ep_uuid}", None),
    ]

    # 3. eportfolio_entries#attachment
    for who in [None, "student", "outsider_session", "student_session"]:
        out.append((who, "GET", f"/eportfolios/{ep}/entries/{ent1}/files/{att_uuid}", None))
    out.append(("student_session", "GET", f"/eportfolios/{ep}/entries/{ent1}/files/no-such-uuid", None))

    # 4. eportfolio_entries#show
    for who in [None, "student", "outsider_session", "student_session"]:
        out.append((who, "GET", f"/eportfolios/{ep}/entries/{ent1}", None))
    out += [
        (None, "GET", f"/eportfolios/{ep_pub}/entries/{s['ep_pub_ent']}", None),
        ("student_session", "GET", f"/eportfolios/{ep}/entries/{ent1}?view=preview", None),
    ]

    # 5. /dashboard/data_exports (HTML: logged-out, teacher with no subs, student with sub, Bearer token)
    for who in [None, "teacher", "teacher_session", "student_session"]:
        out.append((who, "GET", "/dashboard/data_exports", None))

    # 6. /users/:user_id/page_views (CSV, JSON, HTML 406, unauthorized, logged-out, date validation)
    for who in [None, "admin", "outsider_session", "student_session", "admin_session"]:
        out += [
            (who, "GET", f"/users/{stu}/page_views.csv", None),
            (who, "GET", f"/users/{stu}/page_views.json", None),
            (who, "GET", f"/users/{stu}/page_views", None, JSON_HDR),
        ]
    out += [
        ("admin_session", "GET", f"/users/{stu}/page_views", None),
        ("admin_session", "GET", f"/users/{stu}/page_views.csv?start_time=2099-01-01T00:00:00Z", None),
        ("admin_session", "GET", f"/users/{stu}/page_views.csv?start_time=2025-01-02T00:00:00Z&end_time=2025-01-01T00:00:00Z", None),
        ("admin_session", "GET", f"/users/{teach}/page_views.csv", None),
    ]

    return out
