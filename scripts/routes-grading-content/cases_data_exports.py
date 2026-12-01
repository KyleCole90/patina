"""content_exports#show/create/destroy through /dashboard/data_exports (context = current user)."""
DB_QUERIES = ["SELECT string_agg(concat_ws('|', id, context_type, context_id, user_id, export_type, workflow_state, progress, "
              "global_identifiers, settings, created_at, updated_at), E'\\n' ORDER BY id) FROM content_exports",
              "SELECT string_agg(concat_ws('|', tag, strand, priority, max_attempts, run_at, handler), E'\\n' ORDER BY id) FROM delayed_jobs",
              "SELECT count(*) FROM error_reports"]

def cases(s):
    t, st = s["ce_t"], s["ce_s"]
    out = []
    for who in ["teacher_session", "student_session", "teacher", None]:
        out += [(who, "GET", f"/dashboard/data_exports/{t}", None),
                (who, "GET", f"/dashboard/data_exports/{st}", None),
                (who, "GET", f"/dashboard/data_exports/{t}", None, {"Accept": "application/json"}),
                (who, "GET", "/dashboard/data_exports/999999", None)]
    out += [("outsider_session", "DELETE", f"/dashboard/data_exports/{t}", None),
            (None, "DELETE", f"/dashboard/data_exports/{t}", None),
            (None, "POST", "/dashboard/data_exports", None),
            ("student_session", "POST", "/dashboard/data_exports", None),   # running one exists
            ("teacher_session", "POST", "/dashboard/data_exports", [("export_type", "qti")]),
            ("teacher_session", "POST", "/dashboard/data_exports", None),   # now running
            ("teacher_session", "DELETE", f"/dashboard/data_exports/{t}", None),
            ("teacher_session", "DELETE", f"/dashboard/data_exports/{t}", None),
            ("teacher_session", "GET", f"/dashboard/data_exports/{t}", None)]
    return out
