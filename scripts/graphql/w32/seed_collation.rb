# frozen_string_literal: true

# w32 graphql-tail: on top of the w30 seed (ids in ARGV[0]), students whose
# sortable names sort differently under ICU (Rails'
# best_unicode_collation_key) and LOWER(), a quiz, and outcome results for
# each of them. Adds the new ids to ARGV[0].
require "json"
ids = JSON.parse(File.read(ARGV[0]))
course = Course.find(ids["course"])
extra = ["Zed 10", "Zed 9", "zed-a", "Zed, B", "Émile, Z"].map do |n|
  u = User.create!(name: n, sortable_name: n)
  course.enroll_student(u, enrollment_state: "active")
  u
end
quiz = course.quizzes.create!(title: "w32 quiz", quiz_type: "practice_quiz")
quiz.update!(workflow_state: "available")
assignment = Assignment.find(ids["assignment"])
outcome = LearningOutcome.find(ids["outcome"])
alignment = outcome.align(assignment, course)
at = Time.zone.parse("2026-12-01T12:00:00Z")
(extra + [User.find(ids["student_id"])]).each do |u|
  LearningOutcomeResult.create!(learning_outcome: outcome, user: u, context: course, alignment:,
                                associated_asset: assignment, association_type: "Assignment",
                                association_id: assignment.id, title: "#{u.name}, w32", score: 1,
                                possible: 3, mastery: false, submitted_at: at, assessed_at: at)
end
ids["quiz"] = quiz.id
ids["collation_students"] = extra.map(&:id)
File.write(ARGV[0], ids.to_json)
