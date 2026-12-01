"""PATCH twins of ported PUT `update` actions (Rails' resources route both).
Each case runs as PUT and as PATCH; a PATCH diff that the same PUT case
doesn't also show is the twin's fault."""
DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, name, workflow_state, position, require_sequential_progress, updated_at), ',' ORDER BY id) FROM context_modules",
    "SELECT string_agg(concat_ws('|', id, score, grade, workflow_state, grader_id, updated_at), ',' ORDER BY id) FROM submissions",
    "SELECT string_agg(concat_ws('|', id, name, public, updated_at), ',' ORDER BY id) FROM eportfolios",
    "SELECT count(*) FROM submission_comments", "SELECT count(*) FROM versions", "SELECT count(*) FROM delayed_jobs",
    "SELECT count(*) FROM error_reports"]

def cases(s):
    return [c for m in ("PUT", "PATCH") for c in _cases(s, m)]

def _cases(s, method):
    c1 = s["c1"]
    out = []
    for who in ["student_session", "outsider_session", None, "teacher_session"]:
        out += [
            (who, method, f"/courses/{c1}/modules/{s['mod1']}", [("context_module[name]", "Renamed " + str(who))]),
            (who, method, f"/courses/{c1}/assignments/{s['asg']}/submissions/{s['sub_user']}", [("submission[comment]", "hi " + str(who))]),
            (who, method, f"/eportfolios/{s['ep']}", [("eportfolio[name]", "EP " + str(who))]),
        ]
    out += [("teacher", method, f"/courses/{c1}/modules/{s['mod1']}", [("context_module[name]", "tok")]),
            ("teacher_session", method, f"/courses/{c1}/modules/{s['mod1']}.json", [("context_module[name]", "json")]),
            ("student_session", method, f"/eportfolios/{s['ep']}.json", [("eportfolio[name]", "EPj")])]
    return out
