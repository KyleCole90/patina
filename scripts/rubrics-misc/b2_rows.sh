# Row diff after batch 2: each side's bookmarks, imports and their jobs/attachments.
for side in a b; do
  t=$(python3 -c "import json;print(json.load(open('$tmp/$name-setup.json'))['$side']['teacher'])")
  echo "== $side bookmarks"; q "SELECT name, url, position, json FROM bookmarks_bookmarks WHERE user_id=$t ORDER BY position NULLS LAST, name"
  echo "== $side imports"; q "SELECT i.workflow_state, i.progress, i.error_count, i.error_data, a.display_name ~ 'rubric_assessment_upload_[0-9]+\.csv', a.filename, a.content_type, a.size, a.context_type, a.workflow_state, a.file_state, a.namespace FROM rubric_assessment_imports i JOIN attachments a ON a.id=i.attachment_id WHERE i.user_id=$t ORDER BY i.id"
  echo "== $side polls"; q "SELECT p.question, p.description, c.text, s.course_id = (SELECT course_id FROM enrollments WHERE user_id=$t LIMIT 1), s.course_section_id IS NULL, (SELECT count(*) FROM polling_poll_submissions WHERE poll_session_id = s.id) FROM polling_polls p JOIN polling_poll_choices c ON c.poll_id = p.id JOIN polling_poll_sessions s ON s.poll_id = p.id WHERE p.user_id=$t ORDER BY p.id"
done | sed 's/[0-9]\{6,\}/N/g' > $tmp/$name-rows.txt
awk '/^== a/{s="a"} /^== b/{s="b"} {sub(/^== [ab] /,"== "); print > "'$tmp'/'$name'-rows-" s ".txt"}' $tmp/$name-rows.txt
diff $tmp/$name-rows-a.txt $tmp/$name-rows-b.txt && echo "rows: same"
echo "== jobs"; q "SELECT tag, strand, singleton, max_concurrent, priority, queue FROM delayed_jobs WHERE tag LIKE 'RubricAssessmentImport%' ORDER BY id" | sed 's/[0-9]\{6,\}/N/g'
