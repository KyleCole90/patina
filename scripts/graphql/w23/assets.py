"""Use assets.rb on its own copy of the topic fixture."""
from pathlib import Path
docs = json.loads(Path("../../graphql-discussions/docs.json").read_text())
CASES = []
assignment, user, submission = map(str, (S["asset_assignment"], S["student_id"], S["asset_submission"]))
for role in ("teacher", "student", "outsider", "logged-out"):
    pid = S.get(role + "_pid")
    for name, file, doc, args in (
        ("processor", "ops_batch3.rs", "DOC_LTI_ASSET_PROCESSORS_APOLLO", dict(assignmentId=assignment)),
        ("speed", "ops_batch3.rs", "DOC_LTI_ASSET_REPORTS_APOLLO", dict(assignmentId=assignment, studentUserId=user)),
        ("student", "ops_grading.rs", "DOC_LTI_ASSET_REPORTS_FOR_STUDENT_APOLLO", dict(submissionId=submission)),
        ("course", "ops_grading.rs", "DOC_COURSE_ASSIGNMENTS_ASSET_REPORTS_APOLLO", dict(courseID=str(S["course"]), studentId=user)),
        ("assignments", "ops_reads.rs", "DOC_GET_ASSIGNMENTS", dict(courseID=str(S["course"]), studentId=user)),
        ("edit", "", docs["GetDiscussionTopicForEdit_apollo"], dict(discussionTopicId=str(S["g2"]))),
    ):
        CASES.append((name + "-" + role, file, doc, args, pid, "w"))
for label, statement in (("ungrouped", f"UPDATE submissions SET group_id=NULL WHERE id={submission}"),
                         ("none", "UPDATE lti_asset_reports SET visible_to_owner=false"),
                         ("pending", "UPDATE lti_asset_reports SET processing_progress='Pending'")):
    CASES.append((label, "ops_grading.rs", "DOC_LTI_ASSET_REPORTS_FOR_STUDENT_PLAIN",
                  dict(submissionId=submission), S["student_pid"], "w", statement))
