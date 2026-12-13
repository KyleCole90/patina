# frozen_string_literal: true

# A submission whose rubric assessment was redone on a second attempt, so
# attempt 1's assessment lives only in a version (wave 24).
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
assignment = course.assignments.create!(title: "Versioned rubric", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
criterion = { id: "c1", description: "Content", points: 10, ratings: [{ id: "r1", description: "Good", points: 10 }, { id: "r2", description: "Bad", points: 0 }] }
rubric = course.rubrics.create!(title: "Versioned", data: [criterion], points_possible: 10, user: teacher)
assoc = rubric.associate_with(assignment, course, purpose: "grading", use_for_grading: true)
sub = assignment.submit_homework(student, body: "first", submission_type: "online_text_entry")
assoc.assess(user: student, assessor: teacher, artifact: sub, assessment: { assessment_type: "grading", criterion_c1: { points: 10, rating_id: "r1", comments: "great" } })
assoc.assess(user: student, assessor: student, artifact: sub, assessment: { assessment_type: "self_assessment", criterion_c1: { points: 5, comments: "me" } })
sub = assignment.submit_homework(student, body: "second", submission_type: "online_text_entry")
assoc.assess(user: student, assessor: teacher, artifact: sub.reload, assessment: { assessment_type: "grading", criterion_c1: { points: 0, rating_id: "r2", comments: "worse" } })
att = assignment.attachments.create!(uploaded_data: StringIO.new("feedback"), filename: "feedback.txt", display_name: "feedback.txt", user: teacher)
sub.add_comment(author: teacher, comment: "see file", attachments: [att], attempt: sub.attempt)
seed["rv_attachment"] = att.id
seed["rv_assignment"] = assignment.id
seed["rv_submission"] = sub.id
pr = course.assignments.create!(title: "Peer reviewed", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published", peer_reviews: true, description: "<p>Read <a href=\"/courses/#{course.id}/assignments\">this</a></p>")
mod = course.context_modules.create!(name: "PR module")
mod.add_item(type: "assignment", id: pr.id)
seed["pr_assignment"] = pr.id
seed["pr_module"] = mod.id
File.write(ARGV.fetch(0), JSON.generate(seed))
