P = "/courses/{course}/rubric_associations/{ra}/assessments"
def assess(points, comment):
    return [("rubric_assessment[user_id]", "{student_user}"), ("rubric_assessment[assessment_type]", "grading"),
            ("rubric_assessment[criterion_crit1][points]", points), ("rubric_assessment[criterion_crit1][comments]", comment)]
steps = [
    ("assess", "POST", P, assess("5", "nice"), "teacher"),
    ("reassess", "POST", P, assess("0", "worse"), "teacher"),
    ("same again", "POST", P, assess("0", "worse"), "teacher"),
]
mask = {"id", "anonymous_id", "lti_id", "graded_at", "cached_due_date", "submitted_at", "seconds_late", "assessor_name"}
