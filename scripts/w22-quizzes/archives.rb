# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz archives", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
%w[practice_quiz assignment].each do |type|
  quiz = course.quizzes.create!(title: type, quiz_type: type)
  quiz.publish!
  out[type] = quiz.id
  out[:assignment_id] = quiz.assignment_id if quiz.assignment_id
end
mod = course.context_modules.create!(name: "Quiz module")
%w[practice_quiz assignment].each do |type|
  quiz = course.quizzes.create!(title: "Overridden #{type}", quiz_type: type)
  quiz.publish!
  mod.add_item(type: "quiz", id: quiz.id)
  override = quiz.assignment_overrides.create!(set_type: "ADHOC", title: "Custom",
                                                due_at: Time.utc(2027, 2, 8), due_at_overridden: true)
  override.assignment_override_students.create!(user: users[:s])
  out["linked_#{type}"] = quiz.id
end
%w[practice_quiz assignment].each do |type|
  quiz = course.quizzes.create!(title: "Completed #{type}", quiz_type: type, points_possible: 5)
  quiz.publish!
  sub = quiz.generate_submission(users[:s])
  sub.update!(workflow_state: "complete", score: 4, kept_score: 4, finished_at: Time.zone.now)
  out["complete_#{type}"] = quiz.id
end
quiz = course.quizzes.create!(title: "With feedback", quiz_type: "assignment", points_possible: 5)
quiz.publish!
attempt = quiz.generate_submission(users[:s])
attempt.update!(workflow_state: "complete", score: 4, kept_score: 4, finished_at: Time.zone.now)
submission = attempt.reload.submission
submission.submission_comments.create!(author: users[:t], comment: "Review the solution")
submission.submission_drafts.create!(body: "Next try", submission_attempt: 2)
out[:feedback] = quiz.id
puts out.to_json
