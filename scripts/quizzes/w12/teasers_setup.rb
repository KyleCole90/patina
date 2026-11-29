# frozen_string_literal: true

# Twin quizzes with more questions than QUIZ_QUESTIONS_DETAIL_LIMIT (one a fill
# in multiple blanks), for the quizzes#edit teasers.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 QT #{l}", account:, workflow_state: "available")
  t = User.create!(name: "QTT #{l}")
  t.pseudonyms.create!(unique_id: "qtt_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "QT #{l}")
  26.times do |i|
    q.quiz_questions.create!(position: i + 1, question_data: { question_name: "Q #{i} <b>", question_type: "multiple_choice_question",
                                                               points_possible: [1, 2.5, 0][i % 3], question_text: "<p>Pick #{i} &amp; go</p>",
                                                               answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  end
  q.quiz_questions.create!(position: 27, question_data: { question_name: "Blanks", question_type: "fill_in_multiple_blanks_question", points_possible: 2,
                                                          question_text: "<p>[a] and [b]</p>",
                                                          answers: [{ id: 3, text: "x", weight: 100, blank_id: "a" }, { id: 4, text: "y", weight: 100, blank_id: "b" }] })
  q.generate_quiz_data
  q.save!
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
