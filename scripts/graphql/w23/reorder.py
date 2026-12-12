"""Reorder across modules with an unlock date. Use the modules.rb seed."""
CASES = []
table = "ops_modules.rs"
course = str(S["modules_course"])
prepare = (f"UPDATE context_modules SET unlock_at='2027-01-01' WHERE id={S['visible_module']};"
           f"UPDATE attachments SET could_be_locked=false WHERE id={S['module_file']};"
           f"UPDATE wiki_pages SET could_be_locked=false WHERE id=(SELECT content_id FROM content_tags WHERE id={S['page_tag']})")
for role in ("teacher", "student", "observer", "outsider", "logged-out"):
    pid = S.get(role + "_pid")
    CASES.append(("files-" + role, table, "DOC_GET_FILES", {"courseId": course}, pid, "w"))
    for target in ("visible", "graded"):
        fields = {"courseId": course, "moduleId": str(S[target + "_module"]), "oldModuleId": str(S["visible_module"]),
                  "targetPosition": 1, "itemIds": [str(S["file_tag"]), str(S["page_tag"])]}
        CASES.append((f"reorder-{target}-{role}", table, "DOC_REORDER_MODULE_ITEMS", {"input": fields}, pid, "w", prepare))
