"""Matching and nonmatching module content fragments and a saved progression on set C."""
import base64

CASES = []
item = S["module_items"][0]
common = """title type published canDuplicate canUnpublish canManageAssignTo graded
            isLockedByMasterCourse pointsPossible modules { __typename id _id }"""
doc = f"""{{ moduleItem(id:"{item}") {{ content {{
  __typename
  ... on ExternalUrl {{ _id url newTab createdAt updatedAt {common} }}
  ... on ModuleExternalTool {{ _id url createdAt updatedAt {common} }}
  ... on SubHeader {{ {common} }}
}} }} }}"""
for kind in ("ExternalUrl", "ContextExternalTool", "ContextModuleSubHeader", "Assignment"):
    seed = "" if kind == "Assignment" else f"""
        UPDATE content_tags SET content_type='{kind}', content_id=NULL,
          title='Sample', url='https://example.invalid/page', new_tab=true WHERE id={item};
    """
    CASES.append((kind, doc, {}, S["teacher_pid"], "w", seed))

seed = f"""
INSERT INTO context_module_progressions
(id, context_module_id, user_id, workflow_state, created_at, updated_at, root_account_id,
 requirements_met, incomplete_requirements, current_position, current, collapsed)
VALUES (900, {S['module']}, {S['student_id']}, 'started', '2026-12-01', '2026-12-02', {S['root']},
 '--- [{{id: {item}, type: "must_view"}}]', '--- []', 1, true, false);
"""
relay = base64.b64encode(b"ModuleProgression-900").decode()
fields = """id _id collapsed current currentPosition createdAt updatedAt evaluatedAt
  workflowState completedAt completed locked started unlocked contextModule { id _id }
  user { id _id } requirementsMet { __typename id type minPercentage minScore score }
  incompleteRequirements { id }"""
for role in ("teacher", "student", "outsider", "observer"):
    CASES.append((f"progression-{role}", f'{{ node(id:"{relay}") {{ ... on ModuleProgression {{ {fields} }} }} }}',
                  {}, S[role+"_pid"], "w", seed))

# An outdated row can already have the exact values evaluation would save.
# The after_save callback still touches the user under the frozen clock.
unchanged = seed.replace("'started'", "'completed'") + f"""
UPDATE context_module_progressions SET requirements_met=NULL, incomplete_requirements=NULL,
 current_position=NULL, completed_at='2026-12-12 12:00:00', evaluated_at='2026-12-12 12:00:00'
 WHERE id=900;
UPDATE context_modules SET updated_at='2026-12-13' WHERE id={S['module']};
"""
module = base64.b64encode(f"Module-{S['module']}".encode()).decode()
CASES.append(("progression-save", f'{{ node(id:"{module}") {{ ... on Module {{ progression {{ id }} }} }} }}',
              {}, S["student_pid"], "w", unchanged))

rules = f"""
UPDATE courses SET settings='---\n:conditional_release: true\n' WHERE id={S['course']};
INSERT INTO conditional_release_rules (id,course_id,trigger_assignment_id,root_account_id,created_at,updated_at)
VALUES (900,{S['course']},{S['assignment']},{S['root']},now(),now());
INSERT INTO conditional_release_scoring_ranges (id,rule_id,lower_bound,upper_bound,position,root_account_id,created_at,updated_at)
VALUES (900,900,0,1,1,{S['root']},now(),now());
INSERT INTO conditional_release_assignment_sets (id,scoring_range_id,position,root_account_id,created_at,updated_at)
VALUES (900,900,1,{S['root']},now(),now());
INSERT INTO conditional_release_assignment_set_associations (assignment_set_id,assignment_id,position,root_account_id,created_at,updated_at)
VALUES (900,{S['assignment2']},1,{S['root']},now(),now());
""".replace("now()", "'2026-12-01'")
for role in ("teacher", "student"):
    CASES.append((f"mastery-{role}", f"""{{ moduleItem(id:"{item}") {{
        masteryPaths {{ assignmentSetCount awaitingChoice chooseUrl locked stillProcessing }}
    }} }}""", {}, S[role+"_pid"], "w", rules))
