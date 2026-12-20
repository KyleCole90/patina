"""Relay node and legacyNode projections against w30 + w31 seed_b (set C)."""
exec(open(__file__.replace("w34/node.py", "w31/b_common.py")).read())

CASES = []
seed = f"""
INSERT INTO grading_period_groups
(id, course_id, root_account_id, title, workflow_state, weighted, display_totals_for_all_grading_periods, created_at, updated_at)
VALUES (901, {S['course']}, {S['root']}, 'Group', 'active', true, true, '2026-12-12 12:00:00', '2026-12-12 12:00:00');
INSERT INTO outcome_friendly_descriptions
(id, learning_outcome_id, context_type, context_id, description, workflow_state, root_account_id, created_at, updated_at)
VALUES (902, {S['outcome']}, 'Course', {S['course']}, 'Description', 'active', {S['root']}, '2026-12-12 12:00:00', '2026-12-12 12:00:00');
"""


def node(kind, row, fields, sql="", legacy=False):
    root = (f'legacyNode(type:{kind}, _id:"{row}")' if legacy
            else f'node(id:"{rel(kind, row)}")')
    query = f'{{ result: {root} {{ ... on {kind} {{ _id id {fields} }} }} }}'
    for role in ("teacher", "student", "outsider"):
        CASES.append((f"{kind}-{'legacy' if legacy else 'relay'}-{role}", query, {}, S[role + "_pid"], "w", sql))


node("GradingPeriodGroup", 901, "title weighted displayTotals enrollmentTermIds createdAt updatedAt", seed)
node("OutcomeFriendlyDescriptionType", 902, "contextId contextType description learningOutcomeId workflowState createdAt updatedAt", seed)
node("CommentBankItem", S["comment_bank_item"], "comment assignmentId courseId userId createdAt updatedAt")
node("AllocationRule", S["allocation_rule"], "mustReview assessor { id } assessee { id } assignmentId", legacy=True)
node("Discussion", S["topic"], """permissions { reply read update }
    participant { read workflowState discussionTopic { id } }
    discussionEntriesConnection(first:2) { edges { marker:cursor node { id } } }""")
node("DiscussionEntry", S["entry1"], """permissions { reply read update }
    discussionEntryVersions { version message messageIntro }
    entryParticipant { rating read } reportTypeCounts { total }""", legacy=True)
node("UsageRights", 903, "useJustification license legalCopyright", f"""
INSERT INTO usage_rights (id, context_id, context_type, use_justification, license, legal_copyright)
VALUES (903, {S['course']}, 'Course', 'own_copyright', 'private', 'Owner');
""")
