"""Apollo-form UI mutations that select `__typename` twice (fragment and
apollo-client's own). Run with probe.py; GQL_DOCS is extract.py's output."""
import os
CASES = []
compare_reports = True
docs = {d["name"]: d["apollo_doc"] for d in json.load(open(os.environ["GQL_DOCS"]))}
sid, aid, tid, mid, uid = S['submission'], S['assignment'], S['topic'], S['module'], S['student_id']
tag = S['extra']['ModuleItem']
draft = f"""UPDATE submissions SET attempt=1 WHERE id={sid};
UPDATE assignments SET submission_types='online_text_entry,online_upload,online_url' WHERE id={aid};"""
saved = draft + f"""INSERT INTO submission_drafts (submission_id,submission_attempt,body,active_submission_type)
VALUES ({sid},2,'saved','online_text_entry');"""
requirement = f"""UPDATE context_modules SET completion_requirements='---
- :id: {tag}
  :type: must_mark_done
' WHERE id={mid};"""
ops = [
    ("DeleteDiscussionTopic", dict(id=str(tid)), ""),
    ("UpdateSplitScreenViewDeeplyNestedAlert", dict(splitScreenViewDeeplyNestedAlert=False), ""),
    ("UpdateRubricAssessmentReadState", dict(submissionIds=[str(sid)]), ""),
    ("CreateSubmissionDraft", dict(id=str(sid), activeSubmissionType="online_text_entry", attempt=2, body="draft"), draft),
    ("DeleteSubmissionDraft", dict(submissionId=str(sid)), saved),
    ("SetModuleItemCompletion", dict(moduleId=str(mid), itemId=str(tag), done=True), requirement),
]
for op, v, sql in ops:
    for role in ("teacher_pid", "student_pid", "outsider_pid", "logged_out"):
        CASES.append((f"merge-{op}-{role}", None, docs[op], v, S.get(role), "w", sql, op))
