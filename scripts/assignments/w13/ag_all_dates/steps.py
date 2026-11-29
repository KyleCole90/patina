# Rails concatenates `assignment.sub_assignments` (no ORDER BY) dates: the order is normalized
sort = {"all_dates": "*"}
q1 = ("exclude_assignment_submission_types[]=wiki_page&exclude_response_fields[]=description&exclude_response_fields[]=rubric"
      "&include[]=assignments&include[]=discussion_topic&include[]=checkpoints&include[]=all_dates&include[]=module_ids"
      "&override_assignment_dates=false&per_page=50")
q2 = q1.replace("&include[]=module_ids", "").replace("override_assignment_dates=false", "override_assignment_dates=true")
steps = [
    (f"{who} {qn}", "GET", "/api/v1/courses/{course}/assignment_groups?" + q, None, who)
    for who in ("observer", "lone", "s1", "teacher") for qn, q in (("q1", q1), ("q2", q2))
] + [
    (f"cp {who} {qn}", "GET", "/api/v1/courses/{cp}/assignment_groups?" + q, None, who)
    for who in ("s3", "teacher") for qn, q in (("q1", q1), ("q2", q2))
]
