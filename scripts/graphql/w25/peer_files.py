"""GetPeerReviewAssignment on submissions with files and media (w25/seed_pr.rb)."""
CASES = []
F = "ops_grading.rs"
png, pdf, files = S["pr_png"], S["pr_pdf"], S["pr_files"]
canvadocs = ("INSERT INTO plugin_settings(name, settings, disabled, created_at, updated_at) VALUES ('canvadocs', "
             "E'---\\napi_key: k\\nbase_url: http://canvadocs.example.com\\nannotations_supported: true\\n', false, now(), now());")
thumb = f"DELETE FROM thumbnails WHERE parent_id = {png};"
anon = f"UPDATE assignments SET anonymous_peer_reviews = true WHERE id = {files};"
locked = f"UPDATE attachments SET locked = true WHERE id = {png};"
annotations = f"UPDATE assignments SET anonymous_instructor_annotations = true WHERE id = {files};"
unsubmitted = (f"UPDATE submissions SET submission_type = NULL, workflow_state = 'unsubmitted' WHERE assignment_id = {files} "
               f"AND user_id = (SELECT user_id FROM pseudonyms WHERE id = {S['reviewer_pid']});")
states = (("open", ""), ("canvadocs", canvadocs), ("no-thumb", thumb), ("anon", anon), ("locked", locked),
          ("annotations", canvadocs + annotations), ("canvadocs-anon", canvadocs + anon),
          ("unsubmitted", canvadocs + unsubmitted))
for label, sql in states:
    for role in ("reviewer", "teacher", "student"):
        for doc in ("DOC_PEER_REVIEW_ASSIGNMENT_PLAIN", "DOC_PEER_REVIEW_ASSIGNMENT_APOLLO"):
            for asg in ("pr_files", "pr_media"):
                if asg == "pr_media" and label not in ("open", "canvadocs"):
                    continue
                CASES.append((f"{asg}-{label}-{role}-{doc[-5:]}", F, doc,
                              dict(assignmentId=str(S[asg]), userId=str(S["student_id"])), S[role + "_pid"], "w", sql))
