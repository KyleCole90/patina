# frozen_string_literal: true

# Wave 25: a moderated assignment whose rubric assessments come from a TA
# grader with a slot (anonymized assessor, moderated GetRubric).
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
ta = User.create!(name: "W25 Grader TA", short_name: "TA short")
ta_p = ta.pseudonyms.create!(unique_id: "w25_ta_#{Time.now.to_i}_#{rand(99_999)}", account: course.root_account)
course.enroll_ta(ta, enrollment_state: "active")
ta2 = User.create!(name: "W25 Grader TA 2")
course.enroll_ta(ta2, enrollment_state: "active")
assignment = course.assignments.create!(title: "Moderated", points_possible: 10, submission_types: "online_text_entry",
                                        workflow_state: "published")
criterion = { id: "c1", description: "Content", points: 10, ratings: [{ id: "r1", description: "Good", points: 10 }, { id: "r2", description: "Bad", points: 0 }] }
rubric = course.rubrics.create!(title: "Moderated rubric", data: [criterion], points_possible: 10, user: teacher)
assoc = rubric.associate_with(assignment, course, purpose: "grading", use_for_grading: true)
sub = assignment.submit_homework(student, body: "moderated", submission_type: "online_text_entry")
assignment.moderation_graders.create!(user: ta2, anonymous_id: "aaaaa", slot_taken: true)
assignment.moderation_graders.create!(user: ta, anonymous_id: "zzzzz", slot_taken: true)
RubricAssessment.create!(rubric:, rubric_association: assoc, user: student, assessor: ta, artifact: sub,
                         assessment_type: "grading", score: 7,
                         data: [{ id: "r1", criterion_id: "c1", points: 7, comments: "ok", description: "Good" }])
# moderated from here on (a moderated assignment refuses the grade change above)
assignment.update_columns(moderated_grading: true, grader_count: 2, final_grader_id: teacher.id,
                          grader_names_visible_to_final_grader: false)
seed["ta_pid"] = ta_p.id
seed["mod_assignment"] = assignment.id
seed["mod_submission"] = sub.id
seed["mod_ta"] = ta.id
File.write(ARGV.fetch(0), JSON.generate(seed))
