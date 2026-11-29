# frozen_string_literal: true

# Twin quizzes for quiz question create/update with course and user links in the HTML.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 QL #{l}", account:, workflow_state: "available")
  t = User.create!(name: "QLT #{l}")
  t.pseudonyms.create!(unique_id: "qlt_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "QL #{l}")
  qq = q.quiz_questions.create!(question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                 question_text: "<p>old</p>", answers: [{ id: 11, text: "A", weight: 100 }, { id: 12, text: "B", weight: 0 }] })
  { course: c.id, teacher: t.pseudonyms.first.id, user: t.id, quiz: q.id, qq: qq.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
