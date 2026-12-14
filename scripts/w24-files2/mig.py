"""content migrations selective_data with odd overview JSON; export listings."""
CASES = []
J2 = {"accept": "application/json"}
cm = f"/api/v1/courses/{c}/content_migrations"
for k in [k for k in S if k.startswith("cm_")]:
    for t in ("", "?type=attachments", "?type=quizzes", "?type=discussion_topics", "?type=submodules_1", "?type=assignments"):
        CASES.append((f"selective {k} {t}", "GET", f"{cm}/{S[k]}/selective_data{t}", "teacher", J2))
CASES.append(("content exports index", "GET", f"/api/v1/courses/{c}/content_exports", "teacher", J2))
CASES.append(("content export show", "GET", f"/api/v1/courses/{c}/content_exports/{S['ce']}", "teacher", J2))
CASES.append(("content migrations index", "GET", cm, "teacher", J2))
