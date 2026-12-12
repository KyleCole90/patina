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
out[:bank] = course.assessment_question_banks.create!(title: "Options").id
outcome = course.created_learning_outcomes.create!(title: "Learning", short_description: "Learning")
course.root_outcome_group.add_outcome(outcome)
out[:outcome] = outcome.id
quiz = course.quizzes.find(out["assignment"])
quiz.quiz_regrades.create!(quiz_version: quiz.version_number, user: users[:t])
puts out.to_json
