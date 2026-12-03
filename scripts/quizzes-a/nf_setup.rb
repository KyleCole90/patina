# frozen_string_literal: true
# Gate 1 fixture for quiz pages whose quiz is missing: a course with a teacher,
# a student and an outsider, and one published quiz.
require "json"
root = Account.default
mk = lambda do |n|
  u = User.create!(name: "qa #{n}", workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "qa#{n}#{u.id}@example.com", account: root)
  u
end
t, s, o = mk.("teacher"), mk.("student"), mk.("outsider")
c = Course.create!(name: "qa course", account: root, workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
q = c.quizzes.create!(title: "qa quiz")
q.publish!
u = c.quizzes.create!(title: "qa unpublished")
# a graded quiz the student took, its grades posted manually and not yet posted
g = c.quizzes.create!(title: "qa graded", quiz_type: "assignment")
g.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "why" })
g.generate_quiz_data
g.publish!
g.assignment.ensure_post_policy(post_manually: true)
gs = g.generate_submission(s)
Quizzes::SubmissionGrader.new(gs).grade_submission
d = c.quizzes.create!(title: "qa deleted")
d.publish!
d.destroy
gone = Course.create!(name: "qa gone", account: root, workflow_state: "available")
gone.enroll_teacher(t, enrollment_state: "active")
gq = gone.quizzes.create!(title: "gone quiz")
gone.destroy
puts({ gone: gone.id, gq: gq.id,  c: c.id, q: q.id, u: u.id, g: g.id, gs: gs.id, d: d.id, t: t.pseudonym.id, s: s.pseudonym.id, o: o.pseudonym.id }.to_json)
