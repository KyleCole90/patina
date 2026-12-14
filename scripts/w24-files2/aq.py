"""files under /assessment_questions/:id (the question as @context)."""
CASES = []
a = f"/assessment_questions/{S['aq']}/files"
f = f"{a}/{S['aqf']}"
FORM = {"content_type": "application/x-www-form-urlencoded"}
for who in ("teacher", "admin", None):
    CASES.append((f"aq folder {who}", "GET", f"{a}/folder", who, {}))
    CASES.append((f"aq search {who}", "GET", f"{a}/search", who, {}))
    CASES.append((f"aq quota {who}", "GET", f"{a}/quota", who, {}))
    CASES.append((f"aq reorder {who}", "POST", f"{a}/reorder", who, {**FORM, "data": "order=1"}))
    CASES.append((f"aq relative {who}", "GET", f"{f}/foo/bar.txt", who, {}))
    CASES.append((f"aq relative name {who}", "GET", f"{f}/aq.txt", who, {}))
for d in ("x=1", "attachment=x", "attachment[]=x", "attachment[folder_id]=", "attachment[folder_id]=5",
          "attachment[display_name]=y", "attachment=5"):
    CASES.append((f"aq update {d}", "PUT", f, "teacher", {**FORM, "data": d}))
    CASES.append((f"aq update json {d}", "PUT", f, "teacher", {**FORM, "data": d, "accept": "application/json"}))
CASES.append(("aq update other file", "PUT", f"{a}/{S['file']}", "teacher", {**FORM, "data": "x=1"}))
CASES.append(("aq reorder json", "POST", f"{a}/reorder", "teacher", {**FORM, "data": "x=1", "accept": "application/json"}))
CASES.append(("aq relative xhr", "GET", f"{f}/foo", "teacher", {"xhr": True}))
