"""icon_metadata, create_file without a name, differentiated files."""
CASES = []
J2 = {"accept": "application/json"}
for k in ("ok", "arr", "str", "num", "flt", "nul", "tru", "bad", "blank"):
    CASES.append((f"icon metadata {k}", "GET", f"/api/v1/files/{S['icon_' + k]}/icon_metadata", "teacher", J2))
FORM = {**J2, "content_type": "application/x-www-form-urlencoded"}
api = f"/api/v1/courses/{c}/files"
for d in ("size=3", "name=", "name=&size=3", "filename=", "content_type=text/plain", "url=http://example.invalid/",
          "url=http://example.invalid/a.txt", "parent_folder_path=x&size=1"):
    CASES.append((f"create_file {d}", "POST", api, "teacher", {**FORM, "data": d}))
    CASES.append((f"user create_file {d}", "POST", f"/api/v1/users/self/files", "teacher", {**FORM, "data": d}))
for who in ("student", "teacher", None):
    CASES.append((f"differentiated list {who}", "GET", f"{api}?per_page=50", who, J2))
    CASES.append((f"differentiated folder {who}", "GET", f"/api/v1/folders/{S['froot']}/files?per_page=50", who, J2))
for who, path, fid in (("owner", f"/users/{S['owner']}/files/reorder", S["oroot"]),
                       ("admin", f"/accounts/{S['root']}/files/reorder", S["aroot"])):
    CASES.append((f"reorder sub folders {who} {path}", "POST", path, who, {"content_type": "application/x-www-form-urlencoded", "data": f"folder_id={fid}&folder_order=&order="}))
gapi = f"/api/v1/groups/{S['group']}/files"
for d in ("name=g.txt&size=3&submit_assignment=1", "name=g.txt&size=3&submit_assignment=true&on_duplicate=bad",
          "name=g.txt&size=3&submit_assignment=0", "name=g.txt&submit_assignment=1&parent_folder_path=x"):
    CASES.append((f"group create_file {d}", "POST", gapi, "student", {**FORM, "data": d}))
