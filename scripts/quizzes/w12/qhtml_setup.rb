# frozen_string_literal: true

# Twin quizzes whose question and answer HTML link course files, for the questions index.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 QH #{l}", account:, workflow_state: "available")
  t = User.create!(name: "QT #{l}")
  t.pseudonyms.create!(unique_id: "qt_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  att = Attachment.create!(context: c, filename: "pic.png", uploaded_data: StringIO.new("png"), content_type: "image/png")
  link = "<p><img src=\"/courses/#{c.id}/files/#{att.id}/preview\"> and <a href=\"/courses/#{c.id}/files/#{att.id}/download\">file</a></p>"
  q = c.quizzes.create!(title: "QH #{l}")
  q.quiz_questions.new(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1, question_text: link,
                                                         answers: [{ id: 1, text: "A", html: link, weight: 100 }, { id: 2, text: "B", weight: 0, comments_html: link }] }).tap { |x| x.updating_user = t }.save!
  q.quiz_questions.new(position: 2, question_data: { question_name: "E", question_type: "essay_question", points_possible: 1, question_text: "<p>plain</p>", neutral_comments_html: link }).tap { |x| x.updating_user = t }.save!
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
