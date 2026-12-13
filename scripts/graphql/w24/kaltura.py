"""Module file thumbnails for a Kaltura media attachment (wave 24)."""
CASES = []
f = S["module_file"]
mo = (f"INSERT INTO media_objects(media_id, attachment_id, context_type, context_id, workflow_state, root_account_id, created_at, updated_at) "
      f"SELECT '0_ab.c d', {f}, 'Course', {S['modules_course']}, 'active', root_account_id, '2026-03-04', '2026-03-04' FROM attachments WHERE id={f};")
kal = ("INSERT INTO plugin_settings(name, settings, disabled, created_at, updated_at) VALUES ('kaltura', "
       "E'---\\npartner_id: \\'101\\'\\nsubpartner_id: \\'10100\\'\\ndomain: kaltura.example.com\\nresource_domain: cdn.kaltura.example.com\\n', false, now(), now());")
for name, sql in (("kaltura-none", mo), ("kaltura", mo + kal), ("kaltura-video", mo + kal + f"UPDATE attachments SET content_type='video/mp4' WHERE id={f}")):
    for doc, file in (("DOC_GET_MODULE_ITEMS", "ops_modules.rs"), ("DOC_GET_MODULE_ITEMS_STUDENT", "ops_batch2.rs")):
        CASES.append((doc + "-" + name, file, doc, {"moduleId": str(S["visible_module"])}, S["teacher_pid"], "w", sql))
