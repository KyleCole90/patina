"""Use the existing discussion fixture including the student's individual override."""
import json
from pathlib import Path
docs = json.loads(Path("../../graphql-discussions/docs.json").read_text())
CASES = []


def discussion(label, topic="reply_topic", role="teacher", sql="", edit=False, **params):
    if edit:
        doc = docs["GetDiscussionTopicForEdit_apollo"]
        v = {"discussionTopicId": str(S[topic])}
    else:
        doc = docs["GetDiscussionQuery_apollo"]
        v = dict(discussionID=str(S[topic]), perPage=20, page=None, searchTerm=None,
                 rootEntries=True, userSearchId=None, filter="all", unreadBefore=None)
        v.update(params)
    CASES.append((label, "", doc, v, S.get(role + "_pid"), "w", sql))


course = S["course"]
account = f"(SELECT account_id FROM courses WHERE id={course})"
orphan = f"SET session_replication_role = replica; DELETE FROM courses WHERE id={course};"
group = f"UPDATE discussion_topics SET context_type='Group',context_id=99999999 WHERE id={S['reply_topic']}"
multiple = f"""
INSERT INTO assignment_overrides
    (assignment_id, workflow_state, title, set_type, set_id, due_at, due_at_overridden,
     root_account_id, created_at, updated_at)
SELECT assignment_id, 'active', 'section', 'CourseSection',
    (SELECT course_section_id FROM enrollments WHERE course_id={course} AND user_id={S['student_id']} LIMIT 1),
    '2027-02-01', true, root_account_id, created_at, updated_at
FROM assignment_overrides WHERE id={S['override']};
"""
ungraded = f"""
UPDATE assignment_overrides SET discussion_topic_id={S['reply_topic']}, assignment_id=NULL WHERE id={S['override']};
UPDATE assignment_override_students SET discussion_topic_id={S['reply_topic']}, assignment_id=NULL WHERE assignment_override_id={S['override']};
"""
settings = f"UPDATE accounts SET settings=$yaml$---\nconditional_release:\n  value: true\n  locked: true\n$yaml$ WHERE id={account};"
for role in ("teacher", "student", "outsider", "logged-out"):
    discussion("drafts-" + role, role=role, filter="drafts", searchTerm="absent", userSearchId="1234")
    for edit in (True, False):
        label = ("edit" if edit else "read") + "-" + role
        discussion(label + "-multiple", "g6", role, multiple, edit)
        if role in ("teacher", "student"):
            discussion(label + "-no-course", role=role, sql=orphan, edit=edit)
            discussion(label + "-no-group", role=role, sql=group, edit=edit)
            discussion(label + "-inherited", "g6", role, settings, edit)
            if edit:
                discussion(label + "-ungraded", role=role, sql=ungraded, edit=True)
for name, cutoff in (("day", "2027-03-04"), ("offset", "2027-03-04T16:30:00+05:00"),
                     ("bad", "abc"), ("blank", ""), ("none", None)):
    discussion("unread-" + name, filter="unread", unreadBefore=cutoff)
for idx, token in enumerate(("000" + str(S["reply_topic"]), str(S["reply_topic"]) + "extra", "9999999extra", "9223372036854775855")):
    discussion("cast-id-" + str(idx), discussionID=token)
full = docs["GetDiscussionQuery_apollo"]
proj = full[:full.index("      ...Discussion\n")] + """      _id
      entriesTotalPages(perPage: $perPage, rootEntries: $rootEntries, filter: $filter, searchTerm: $searchTerm, unreadBefore: $unreadBefore) @skip(if: true)
      discussionEntriesConnection(after: $page, first: $perPage, searchTerm: $searchTerm, rootEntries: $rootEntries, filter: $filter, userSearchId: $userSearchId, unreadBefore: $unreadBefore) {
        nodes { _id }
      }
    }
  }
}"""
for skip in ("true", "false"):
    CASES.append(("directive-" + skip, "", proj.replace("if: true", "if: " + skip),
                  dict(discussionID=str(S["reply_topic"]), perPage=0), S["teacher_pid"], "w"))
