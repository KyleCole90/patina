"""Moderated grading reads (w25/seed_mod.rb): the anonymized assessor on
GetReviewerSubmission and GetRubric's moderated submission."""
from base64 import urlsafe_b64encode
CASES = []
F = "ops_grading.rs"
asg, sub = S["mod_assignment"], S["mod_submission"]
relay = urlsafe_b64encode(f"Submission-{sub}".encode()).decode().rstrip("=")
published = f"UPDATE assignments SET grades_published_at = '2026-05-01' WHERE id = {asg};"
posted = f"UPDATE submissions SET posted_at = '2026-05-01' WHERE id = {sub};"
visible = f"UPDATE assignments SET grader_names_visible_to_final_grader = true WHERE id = {asg};"
no_slot = f"UPDATE moderation_graders SET slot_taken = false WHERE user_id = {S['mod_ta']};"
# the assessment's association deleted; or replaced by one on another rubric
assoc = f"rubric_associations WHERE association_type = 'Assignment' AND association_id = {asg}"
deleted = f"UPDATE {assoc};".replace("rubric_associations WHERE", "rubric_associations SET workflow_state = 'deleted' WHERE")
replaced = (
    f"CREATE TEMP TABLE w25r AS SELECT * FROM rubrics WHERE id = (SELECT rubric_id FROM {assoc});"
    "UPDATE w25r SET id = nextval('rubrics_id_seq'), data = replace(data, 'c1', 'c2');"
    "INSERT INTO rubrics SELECT * FROM w25r;"
    f"CREATE TEMP TABLE w25a AS SELECT * FROM {assoc};"
    + deleted +
    "UPDATE w25a SET id = nextval('rubric_associations_id_seq'), rubric_id = (SELECT id FROM w25r), hide_points = true, created_at = now();"
    "INSERT INTO rubric_associations SELECT * FROM w25a; DROP TABLE w25r; DROP TABLE w25a;"
)
states = (("open", ""), ("assoc-deleted", deleted), ("assoc-replaced", replaced), ("published", published), ("posted", posted), ("published-posted", published + posted),
          ("visible", visible), ("no-slot", no_slot))
base = f"UPDATE rubric_assessments SET artifact_attempt = NULL WHERE artifact_type = 'Submission' AND artifact_id = {sub};"
for label, sql in states:
    sql = base + sql
    for role in ("teacher", "student", "ta", "outsider"):
        pid = S.get(role + "_pid")
        CASES.append((f"reviewer-{label}-{role}", F, "DOC_REVIEWER_SUBMISSION_PLAIN",
                      dict(assignmentId=str(asg), userId=str(S["student_id"])), pid, "w", sql))
        for doc in ("DOC_GET_RUBRIC_PLAIN", "DOC_GET_RUBRIC_APOLLO"):
            CASES.append((f"rubric-{doc[-5:]}-{label}-{role}", F, doc,
                          dict(assignmentLid=str(asg), submissionID=relay, courseID=str(S["course"]), submissionAttempt=0),
                          pid, "w", sql))
