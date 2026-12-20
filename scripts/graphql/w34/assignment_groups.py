"""Set C. Exercise the non-empty sides of the assignment-group and LTI queries."""
CASES = []
setup = f"""
UPDATE assignment_groups SET rules='never_drop:{S['assignment']}' WHERE id={S['assignment_group']};
INSERT INTO context_external_tools (context_id,context_type,root_account_id,name,shared_secret,
 consumer_key,workflow_state,created_at,updated_at,settings)
 VALUES ({S['course']},'Course',{S['root']},'Local tool','test','local','active','2026-12-10','2026-12-10',
 $yaml$---
:homework_submission:
  :text: Local homework
  :url: https://localhost/submit
  :icon_url: https://localhost/icon
  :canvas_icon_class: icon-link
  :message_type: ContentItemSelectionRequest
$yaml$);
"""
for role in ("teacher", "admin", "student", "observer"):
    CASES.append((role+"-group", """{ assignmentGroup(id:%s) {
      rules { neverDrop { id _id name } }
      gradesConnection(first:2) { edges { cursor node { currentScore finalScore overrideScore } }
        pageInfo { hasNextPage } }
    } }""" % S['assignment_group'], {}, S[role+"_pid"], "w", setup))
    CASES.append((role+"-tool", """{ allCourses {
      externalToolsConnection(first:2) { nodes { _id settings { homeworkSubmission {
        __typename text url iconUrl canvasIconClass messageType
      } } } }
    } }""", {}, S[role+"_pid"], "w", setup))
