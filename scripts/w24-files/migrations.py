"""Migration sites: epub/web_zip feature off, content migration update and
selective_data errors, import page banks and tools, Quizzes 2 retry export."""
CASES = []
H = "text/html"


def req(name, method, path, who="teacher", data=None, accept="application/json"):
    opts = {"accept": accept}
    if data is not None:
        opts.update({"data": data, "content_type": "application/x-www-form-urlencoded"})
    CASES.append((name, method, path, who, opts))


cm = f"/api/v1/courses/{c}/content_migrations"
req("epub index feature off", "GET", "/api/v1/epub_exports")
req("epub create feature off", "POST", f"/api/v1/courses/{c}/epub_exports", data="")
req("epub show feature off", "GET", f"/api/v1/courses/{c}/epub_exports/1")
req("web zip feature off", "GET", f"/api/v1/courses/{c}/web_zip_exports")
req("web zip show feature off", "GET", f"/api/v1/courses/{c}/web_zip_exports/1")
req("cm update bogus type", "PUT", f"{cm}/{S['cm_bogus']}", data="x=1")
req("cm update bogus type bad source", "PUT", f"{cm}/{S['cm_bogus']}", data="settings[source_course_id]=99999999")
req("cm update nil type", "PUT", f"{cm}/{S['cm_nil']}", data="x=1")
req("selective no overview", "GET", f"{cm}/{S['cm_plain']}/selective_data")
req("selective overview gone", "GET", f"{cm}/{S['cm_gone']}/selective_data")
req("selective overview gone typed", "GET", f"{cm}/{S['cm_gone']}/selective_data?type=attachments")
req("import page", "GET", f"/courses/{c}/content_migrations", accept=H)
req("migrators", "GET", f"{cm}/migrators")
qc = S["qcourse"]
req("quizzes2 export retry", "POST", f"/api/v1/courses/{qc}/content_exports",
    data=f"export_type=quizzes2&quiz_id={S['quiz']}&failed_assignment_id={S['failed_asg']}")
req("quizzes2 export retry missing", "POST", f"/api/v1/courses/{qc}/content_exports",
    data=f"export_type=quizzes2&quiz_id={S['quiz']}&failed_assignment_id=99999999")
req("quizzes2 export", "POST", f"/api/v1/courses/{qc}/content_exports",
    data=f"export_type=quizzes2&quiz_id={S['quiz']}")
req("blueprint add cross root", "PUT", f"/api/v1/courses/{S['bp_sub']}/blueprint_templates/default/update_associations",
    who="admin", data=f"course_ids_to_add[]={S['xcourse']}")
