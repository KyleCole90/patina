A = "/api/v1/courses/{course}/assignments"
def asg(att, name, types=("student_annotation", "online_text_entry"), **kw):
    d = {"name": name, "points_possible": 10, "submission_types": list(types), "assignment_group_id": "{group}"}
    if att is not None:
        d["annotatable_attachment_id"] = att
    d.update(kw)
    return {"assignment": d}
steps = [
    ("student 403", "POST", A, asg("{with_ur}", "S"), "student"),
    ("with usage rights", "POST", A, asg("{with_ur}", "Annotated Test"), "teacher"),
    ("same file again (rename)", "POST", A, asg("{with_ur}", "Again"), "teacher"),
    ("no usage rights (locked copy)", "POST", A, asg("{no_ur}", "Locked", types=("student_annotation",)), "teacher"),
    ("annotation only, int id", "POST", A, asg(0, "Zero"), "teacher"),
    ("foreign file", "POST", A, asg("{foreign}", "Foreign"), "teacher"),
    ("missing id", "POST", A, asg(None, "Missing"), "teacher"),
    ("with group category", "POST", A, asg("{with_ur}", "Grouped", group_category_id="{gc}"), "teacher"),
    ("not annotation type", "POST", A, asg("{no_ur}", "Text only", types=("online_text_entry",)), "teacher"),
    ("files list", "GET", "/api/v1/courses/{course}/files?per_page=50&sort=created_at", None, "teacher"),
    ("folders", "GET", "/api/v1/courses/{course}/folders?per_page=50", None, "teacher"),
]
mask = {"id", "html_url", "url", "annotatable_attachment_id", "assignment_id", "secure_params", "lti_context_id",
        "speed_grader_url", "submissions_download_url", "position", "folder_id", "parent_folder_id", "files_url", "folders_url",
        "thumbnail_url", "all_url", "preview_url", "lock_explanation", "uuid", "updated_at", "created_at", "modified_at"}
