# frozen_string_literal: true

# Twin quizzes with calculated, multiple dropdowns and missing word questions, for quizzes#edit.
require Rails.root.join("spec/factories/quiz_factory").to_s
include Factories
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 ET #{l}", account:, workflow_state: "available")
  t = User.create!(name: "ETT #{l}")
  t.pseudonyms.create!(unique_id: "ett_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "ET #{l}")
  q.quiz_questions.create!(question_data: multiple_dropdowns_question_data)
  q.quiz_questions.create!(question_data: calculated_question_data)
  q.quiz_questions.create!(question_data: { question_name: "Missing", question_type: "missing_word_question", points_possible: 1,
                                            question_text: "<p>The sky is</p>", text_after_answers: "<p>today.</p>",
                                            answers: [{ id: 7, text: "blue", weight: 100, comments: "yes" }, { id: 8, text: "green", weight: 0 }] })
  q.quiz_questions.create!(question_data: { question_name: "Empty dd", question_type: "multiple_dropdowns_question", question_text: "[x]", answers: [], points_possible: 1 })
  q.generate_quiz_data
  q.workflow_state = "available"
  q.save
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
