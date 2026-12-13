"""Smaller files sites: API POST show, create_pending, create_file, group files tab."""
CASES = []
J = {"accept": "application/json"}


def req(name, method, path, who="teacher", data=None, accept="application/json", ctype="application/x-www-form-urlencoded"):
    opts = {"accept": accept}
    if data is not None:
        opts.update({"data": data, "content_type": ctype})
    CASES.append((name, method, path, who, opts))


fid = S["file"]
req("api post show", "POST", f"/api/v1/files/{fid}", data="")
req("api post show include", "POST", f"/api/v1/files/{fid}", data="include[]=user")
req("api post show method get", "POST", f"/api/v1/files/{fid}", data="_method=get")
req("api post show method options", "POST", f"/api/v1/files/{fid}", data="_method=options")
req("api post show student", "POST", f"/api/v1/files/{fid}", who="other", data="")
req("pending no attachment", "POST", "/files/pending", data="x=1")
req("pending string attachment", "POST", "/files/pending", data="attachment=x")
req("pending no code", "POST", "/files/pending", data="attachment[filename]=a.txt")
req("pending bad code", "POST", "/files/pending", data="attachment[context_code]=bogus_1&attachment[filename]=a.txt")
req("pending missing course", "POST", "/files/pending", data="attachment[context_code]=course_99999999&attachment[filename]=a.txt")
req("pending no code message", "POST", "/files/pending", data="attachment[intent]=message&attachment[filename]=a.txt")
req("pending no code discussion", "POST", "/files/pending", data="attachment[intent]=attach_discussion_file")
req("pending no code html", "POST", "/files/pending", data="attachment[filename]=a.txt", accept="text/html")
req("create_file no name", "POST", f"/api/v1/courses/{c}/files", data="size=10")
req("create_file no name user", "POST", f"/api/v1/users/self/files", who="student", data="size=10")
req("group files ok", "GET", f"/groups/{S['group']}/files", who="student", accept="text/html")
req("group files tab hidden", "GET", f"/groups/{S['hgroup']}/files", who="student", accept="text/html")
H = "text/html"
cdl = f"/courses/{c}/files"
req("deleted download other", "GET", f"{cdl}/{S['gone']}/download", who="student", accept=H)
req("deleted download owner", "GET", f"{cdl}/{S['gone']}/download", accept=H)
req("deleted download owner json", "GET", f"{cdl}/{S['gone']}/download")
req("deleted download anon", "GET", f"/files/{S['gone']}/download", who=None, accept=H)
req("deleted download bare other", "GET", f"/files/{S['gone']}/download", who="student", accept=H)
req("deleted download bare owner", "GET", f"/files/{S['gone']}/download", accept=H)
req("deleted image preview owner", "GET", f"{cdl}/{S['gone_img']}/download?preview=1", accept=H)
req("deleted group file other", "GET", f"/groups/{S['group']}/files/{S['ggone']}/download", who="teacher", accept=H)
req("deleted group file owner", "GET", f"/groups/{S['group']}/files/{S['ggone']}/download", who="student", accept=H)
req("deleted group inline", "GET", f"/groups/{S['group']}/files/{S['ggone']}?inline=1", who="teacher", accept=H)
req("download missing course", "GET", "/courses/99999999/files/1/download", accept=H)
req("download deleted course ctx", "GET", f"/courses/99999998/files/{S['file']}/download", who=None, accept=H)
req("download merged user", "GET", f"/users/{S['merged_from']}/files/{S['mfile']}/download", who="admin", accept=H)
req("relative not found", "GET", f"{cdl}/{S['file']}/nope/missing.txt", accept=H)
req("relative not found student", "GET", f"{cdl}/{S['file']}/nope/missing.txt", who="student", accept=H)
req("relative not found other", "GET", f"{cdl}/{S['file']}/nope/missing.txt", who="other", accept=H)
