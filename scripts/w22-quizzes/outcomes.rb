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
outcome = course.created_learning_outcomes.create!(title: "Learning", short_description: "Learning")
course.root_outcome_group.add_outcome(outcome)
bank = course.assessment_question_banks.create!(title: "Resources")
outcome.align(bank, course, mastery_score: 0.75)
quiz = course.quizzes.create!(title: "Knowledge check", quiz_type: "assignment", allowed_attempts: -1)
out[:questions] = 2.times.map do |i|
  data = {
    question_type: "multiple_choice_question", question_name: "Pick #{i}", question_text: "Which?", points_possible: 1,
    answers: [{ id: 11, text: "Yes", weight: 100 }, { id: 12, text: "No", weight: 0 }]
  }
  aq = bank.assessment_questions.create!(question_data: data, updating_user: users[:t])
  quiz.quiz_questions.create!(assessment_question: aq, question_data: aq.question_data, saving_user: users[:t], position: i + 1).id
end
quiz.generate_quiz_data(persist: true)
quiz.publish!
sub = quiz.generate_submission(users[:s])
out[:quiz] = quiz.id
out[:sub] = sub.id
out[:token] = sub.validation_token
puts out.to_json
