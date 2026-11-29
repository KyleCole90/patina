# frozen_string_literal: true

# Twin quizzes and course files for quiz question saves whose HTML links the file.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 QF #{l}", account:, workflow_state: "available")
  t = User.create!(name: "QFT #{l}")
  t.pseudonyms.create!(unique_id: "qft_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  f = Attachment.create!(context: c, filename: "pic.png", uploaded_data: StringIO.new("png"), content_type: "image/png")
  q = c.quizzes.create!(title: "QF #{l}")
  qq = q.quiz_questions.create!(question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                 question_text: "some text", answers: [{ id: 11, text: "A", weight: 100 }, { id: 12, text: "B", weight: 0 }] })
  tq = Quizzes::QuizQuestion.create!(quiz: q, question_data: { question_text: "some text" })
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id, qq: qq.id, tq: tq.id, file: f.id, uuid: f.uuid }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
