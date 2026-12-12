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
out[:attempts] = []
%w[full_credit current_and_previous_correct current_correct_only no_regrade disabled].each do |option|
  quiz = course.quizzes.create!(title: option, quiz_type: "practice_quiz", allowed_attempts: -1)
  data = {
    question_name: "Pick", question_type: "multiple_choice_question", question_text: "Primary?", points_possible: 2,
    answers: [{ id: 11, text: "Red", weight: 100 }, { id: 12, text: "Green", weight: 0 }]
  }
  qq = quiz.quiz_questions.create!(position: 1, saving_user: users[:t], question_data: data)
  quiz.generate_quiz_data
  quiz.publish!
  sub = quiz.generate_submission(users[:s])
  regrade = quiz.quiz_regrades.create!(quiz_version: quiz.version_number, user: users[:t])
  regrade.quiz_question_regrades.create!(quiz_question_id: qq.id, regrade_option: option)
  out[:attempts] << [option, quiz.id, qq.id, sub.validation_token]
end
puts out.to_json
