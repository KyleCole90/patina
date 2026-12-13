"""files#update and files#destroy (non-API) edge cases."""
CASES = []
cfl = f"/courses/{c}/files"
FORM = {"content_type": "application/x-www-form-urlencoded"}


def form(name, method, path, data="", who="teacher", fmt="json"):
    opts = {**FORM, "data": data}
    if fmt == "json":
        opts["accept"] = "application/json"
    CASES.append((name, method, path, who, opts))


f = f"{cfl}/{S['file']}"
form("update no attachment param", "PUT", f, "x=1")
form("update no attachment param html", "PUT", f, "x=1", fmt="html")
form("update no attachment param student", "PUT", f, "x=1", who="student")
form("update string attachment", "PUT", f, "attachment=x")
form("update array attachment", "PUT", f, "attachment[]=x")
form("update lock_at", "PUT", f, "attachment[lock_at]=2026-06-01T10:00:00Z")
form("update lock_at local", "PUT", f, "attachment[lock_at]=2026-06-01 10:00")
form("update lock_at past", "PUT", f, "attachment[lock_at]=2026-01-01T10:00:00Z")
form("update unlock_at", "PUT", f, "attachment[unlock_at]=2026-07-01T10:00:00Z&attachment[display_name]=later.txt")
form("update blank lock_at", "PUT", f, "attachment[lock_at]=")
form("update junk lock_at", "PUT", f, "attachment[lock_at]=junk")
form("update lock_at html", "PUT", f, "attachment[lock_at]=2026-06-01T10:00:00Z", fmt="html")
form("update user uploaded_data", "PUT", f"/users/{S['student']}/files/{S['user_file']}", "attachment[uploaded_data]=x&attachment[display_name]=y", who="student")
form("destroy replace admin", "DELETE", f"{cfl}/{S['replaceable']}?replace=1", who="admin")
form("destroy replace admin html", "DELETE", f"{cfl}/{S['replaceable']}?replace=true", who="admin", fmt="html")
form("destroy replace teacher", "DELETE", f"{cfl}/{S['replaceable']}?replace=1")
form("destroy replace user file", "DELETE", f"/files/{S['user_file']}?replace=1", who="admin")
form("destroy replace user file self", "DELETE", f"/files/{S['user_file']}?replace=1", who="student")
form("destroy blueprint locked", "DELETE", f"{cfl}/{S['locked_child']}")
form("destroy blueprint free", "DELETE", f"{cfl}/{S['free_child']}")
form("destroy blueprint free html", "DELETE", f"{cfl}/{S['free_child']}", fmt="html")
