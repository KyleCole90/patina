"""files#show HTML corners, users#files, files#index (round 2)."""
CASES = []
J2 = {"accept": "application/json"}


def get(name, path, who="teacher", **extra):
    CASES.append((name, "GET", path, who, extra))


cf = f"/courses/{c}/files"
for who in ("teacher", "student", None):
    get(f"flash swf {who}", f"{cf}/{S['swf']}", who)
    get(f"flash bin {who}", f"{cf}/{S['swf2']}", who)
get("flash inline", f"{cf}/{S['swf']}?inline=1")
get("study assist student", f"/courses/{S['scourse']}/files/{S['sfile']}", "student")
get("study assist teacher", f"/courses/{S['scourse']}/files/{S['sfile']}")
get("study assist student json", f"/courses/{S['scourse']}/files/{S['sfile']}", "student", **J2)
ou = f"/users/{S['owner']}/files"
for who in ("admin", "teacher", "student", "other", "owner"):
    get(f"user file show {who}", f"{ou}/{S['owner_file']}", who)
    get(f"user file bare {who}", f"/files/{S['owner_txt']}", who)
    get(f"users files {who}", ou, who)
get("merged user file mto", f"/users/{S['mfrom']}/files/{S['mfile']}", "mto")
get("merged user file admin", f"/users/{S['mfrom']}/files/{S['mfile']}", "admin")
get("merged user file other", f"/users/{S['mfrom']}/files/{S['mfile']}", "other")
get("files index student", "/files", "student")
get("files index admin", "/files", "admin")
for oc in (f"course_{c}", f"group_{S['group']}", f"course_{c},group_{S['sgroup']}", "user_1", "junk",
           f"group_{S['agroup']}", "", f"course_{S['gcourse']}"):
    get(f"files index only {oc!r}", f"/files?{q({'only_contexts': oc})}", "student")
get("files index only list", f"/files?only_contexts[]=course_{c}&only_contexts[]=group_{S['group']}", "student")
get("files index only hash", f"/files?only_contexts[a]=course_{c}", "student")
get("module gated logged out", f"/api/v1/files/{S['gated']}", None, **J2)
get("module gated student", f"/api/v1/files/{S['gated']}", "student", **J2)
get("avatar include", f"/api/v1/files/{S['file']}?include[]=avatar", "teacher", **J2)
get("avatar include logged out", f"/api/v1/courses/{S['mcourse']}/files?include[]=avatar", None, **J2)
get("enhanced preview", f"/api/v1/files/{S['file']}?include[]=enhanced_preview_url", "teacher", **J2)
get("enhanced preview user", f"/api/v1/files/{S['owner_file']}?include[]=enhanced_preview_url", "owner", **J2)
get("user file verifier logged out", f"{ou}/{S['owner_file']}?verifier={S['owner_file_uuid']}", None)
get("user txt verifier logged out", f"{ou}/{S['owner_txt']}?verifier={S['owner_txt_uuid']}", None)
get("user file no verifier logged out", f"{ou}/{S['owner_file']}", None)
get("merged file verifier logged out", f"/users/{S['mfrom']}/files/{S['mfile']}?verifier={S['mfile_uuid']}", None)
