# frozen_string_literal: true

# Twin quizzes a student starts, then backs up after logging out.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 Anon #{l}", account:, workflow_state: "available")
  u = User.create!(name: "AB #{l}")
  u.pseudonyms.create!(unique_id: "ab_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(u, enrollment_state: "active")
  q = c.quizzes.create!(title: "Anon #{l}", quiz_type: "practice_quiz")
  q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                         question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  q.generate_quiz_data
  q.publish!
  { course: c.id, quiz: q.id, qq: q.quiz_questions.first.id, ps: u.pseudonyms.first.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
