"""Run modules.rb after w22/seed.rb, then use ../w22/probe.py."""
CASES = []
for role in ("teacher", "student", "observer", "outsider", "logged-out"):
    pid = S.get(role + "_pid")
    for name, file in (("DOC_GET_MODULES", "ops_modules.rs"), ("DOC_GET_MODULES_STUDENT", "ops_batch3.rs")):
        CASES.append((f"{name}-{role}", file, name, {"courseId": str(S["modules_course"])}, pid, "w"))
    for name, file in (("DOC_GET_MODULE_ITEM_TITLES", "ops_modules.rs"), ("DOC_GET_MODULE_ITEMS", "ops_modules.rs"),
                       ("DOC_GET_MODULE_ITEMS_STUDENT", "ops_batch2.rs")):
        for kind in ("visible", "hidden", "graded"):
            CASES.append((f"{name}-{kind}-{role}", file, name, {"moduleId": str(S[kind + "_module"])}, pid, "w"))

for key, yaml in (("string", "--- scalar"), ("hash", "---\n:id: 4"), ("scalar", "---\n- must_view"),
                  ("missing-id", "---\n- :type: must_view"), ("missing-type", "---\n- :id: 4"),
                  ("valid", "---\n- :id: 4\n  :type: must_view")):
    sql = f"UPDATE context_module_progressions SET requirements_met='{yaml}' WHERE id={S['progression']}"
    CASES.append((key, "ops_batch3.rs", "DOC_GET_MODULES_STUDENT", {"courseId": str(S["modules_course"])}, S["observer_pid"], "w", sql))

for role in ("teacher", "student", "observer"):
    sql = (f"UPDATE assignments SET only_visible_to_overrides=false WHERE id={S['individual']};"
           f"UPDATE submissions SET workflow_state='unsubmitted' WHERE assignment_id={S['individual']}")
    CASES.append(("submissions-" + role, "ops_batch2.rs", "DOC_GET_MODULE_ITEMS_STUDENT", {"moduleId": str(S["graded_module"])}, S[role + "_pid"], "w", sql))
    sql = f"UPDATE attachments SET locked=true WHERE id={S['module_file']}"
    CASES.append(("locked-file-" + role, "ops_batch2.rs", "DOC_GET_MODULE_ITEMS_STUDENT", {"moduleId": str(S["visible_module"])}, S[role + "_pid"], "w", sql))
thumb = f"""INSERT INTO thumbnails(parent_id, thumbnail, content_type, filename, size, created_at, updated_at, uuid)
VALUES({S['module_file']}, 'thumb', 'image/png', 'thumb.png', 42, '2026-03-04', '2026-03-04', 'thumb-id');"""
for name, sql in (("thumb", thumb), ("thumb-locked", thumb + f"UPDATE attachments SET locked=true WHERE id={S['module_file']}"),
                  ("file-null", f"UPDATE content_tags SET content_id=NULL WHERE id={S['file_tag']}"),
                  ("file-zero", f"UPDATE content_tags SET content_id=0 WHERE id={S['file_tag']}"),
                  ("unknown", f"UPDATE content_tags SET content_type='UnknownItem' WHERE id={S['file_tag']}")):
    for doc, file in (("DOC_GET_MODULE_ITEMS", "ops_modules.rs"), ("DOC_GET_MODULE_ITEMS_STUDENT", "ops_batch2.rs")):
        CASES.append((doc + "-" + name, file, doc, {"moduleId": str(S["visible_module"])}, S["teacher_pid"], "w", sql))
