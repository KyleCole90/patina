# The shared id helpers: an id no Rails reading finds ("abc", "-1", "~1")
# must answer like a missing numeric id, on a route behind each helper.
E_ROUTES = [
    "/api/v1/courses/{c}/assignments/{X}",            # assignments parse_id
    "/api/v1/courses/{c}/assignment_groups/{X}",
    "/api/v1/calendar_events/{X}",                     # calendar parse_id
    "/api/v1/appointment_groups/{X}",
    "/api/v1/users/{X}/missing_submissions",          # dashboard parse_local_id
    "/api/v1/courses/{c}/todo",
    "/api/v1/eportfolios/{X}",                         # eportfolios local_id
    "/api/v1/courses/{c}/content_migrations/{X}",      # migrations parse_id
    "/api/v1/polls/{X}",                               # polls_ai parse_id
    "/api/v1/courses/{c}/assignments/{a}/submissions/{X}",  # submissions parse_local_id
    "/api/v1/courses/{c}/enrollments/{X}",             # enrollments local_id
    "/api/v1/sections/{X}",
    "/api/v1/courses/{c}/outcome_groups/{X}",          # outcomes_rubrics parse_id
    "/api/v1/courses/{c}/rubrics/{X}",
    "/api/v1/users/{X}/profile",                       # users parse_local_id
    "/api/v1/users/{X}/avatars",
    "/api/v1/group_categories/{X}",                    # groups_collab local_id
    "/api/v1/groups/{X}/users",
    "/api/v1/courses/{c}/external_tools/{X}",          # lti local_id
    "/api/v1/accounts/{X}/developer_keys",             # dev_keys local_id
    "/courses/{c}/pages/{X}",                          # pages html parse_id
    "/courses/{c}/assignments/{X}",
    "/calendar_events/{X}",
    "/eportfolios/{X}",
]


def helpers_e(s):
    vals = dict(c=s["course"], a=s["asg_open"])
    out = []
    for tmpl in E_ROUTES:
        accept = "application/json" if tmpl.startswith("/api/") else HTML
        for form in ["abc", "-1", "~1", "5abc"]:
            path = tmpl.format(X=form, **vals)
            for who in ["admin", "teacher", None]:
                out.append(Case(f"E {path} {who}", path, who, accept=accept))
    return out


SETS["E"] = helpers_e
