# frozen_string_literal: true

# Twin quizzes with fill in multiple blanks questions (with and without answers), for quizzes#edit.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 FE #{l}", account:, workflow_state: "available")
  t = User.create!(name: "FET #{l}")
  t.pseudonyms.create!(unique_id: "fet_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "FE #{l}")
  q.quiz_questions.create!(question_data: { name: "Quiz Questions", question_type: "fill_in_multiple_blanks_question", question_text: "[color1]", answers: [], points_possible: 1 })
  q.quiz_questions.create!(question_data: { question_name: "Blanks", question_type: "fill_in_multiple_blanks_question", points_possible: 2,
                                            question_text: "<p>[a] and [b]</p>",
                                            answers: [{ id: 3, text: "x", weight: 100, blank_id: "a", comments: "c" }, { id: 4, text: "y", weight: 100, blank_id: "b" },
                                                      { id: 5, text: "z", weight: 100, blank_id: "a" }] })
  q.generate_quiz_data
  q.workflow_state = "available"
  q.save
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
