"""Set C. Exercise a real sub-assignment as well as the disabled feature."""
parent = S["pr_assignment"]
course = S["course"]
setup = f"""
UPDATE courses SET is_public=true WHERE id={course};
INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at)
VALUES ('Account',{S['root']},'graphql_persisted_queries','on','2026-12-12','2026-12-12');
"""
enabled = setup + f"""
INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at)
VALUES ('Course',{course},'peer_review_allocation_and_grading','on','2026-12-12','2026-12-12');
INSERT INTO assignments (id,type,parent_assignment_id,context_type,context_id,root_account_id,
    assignment_group_id,title,workflow_state,points_possible,submission_types,created_at,updated_at)
SELECT 99001,'PeerReviewSubAssignment',id,context_type,context_id,root_account_id,
    assignment_group_id,'Peer review','published',7,'peer_review',created_at,updated_at
FROM assignments WHERE id={parent};
"""
flags = f'{{ assignment(id:"{parent}") {{ peerReviews {{ acrossSections submissionRequired pointsPossible }} }} }}'
child = """{ __typename id _id name htmlUrl pointsPossible parentAssignmentId
    parentAssignment { id _id name } assignmentType }"""
query = f"""{{ peerReviewSubAssignment(id:"99001") {child}
  assignment(id:"{parent}") {{
    peerReviewSubAssignment {child}
    allocationRules {{ __typename count missing: count(filter: {{searchTerm:"does-not-match"}})
      rulesConnection(first:1) {{ nodes {{ id mustReview assessor {{ id name }} assessee {{ _id }} }}
      edges {{ cursor node {{ _id reviewPermitted }} }} pageInfo {{ hasNextPage }} }} }}
  }}
}}"""
CASES = []
for role in ("teacher", "admin", "student", "observer", "anonymous"):
    pid = S.get(role + "_pid")
    for case, doc, pre in (("off", flags, setup), ("on", flags, enabled), ("child", query, enabled)):
        if pid is None:
            doc = {"operationName": "GetModulesStudentQuery", "query": doc, "variables": {"courseId": str(course)}}
        CASES.append((case + "-" + role, doc, {}, pid, "w", pre))
