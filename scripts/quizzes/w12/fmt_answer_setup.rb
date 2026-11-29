# frozen_string_literal: true

# Twin quiz submissions on a numerical question, for quiz_submission_questions#formatted_answer.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 FA #{l}", account:, workflow_state: "available")
  s = User.create!(name: "FAS #{l}")
  sp = s.pseudonyms.create!(unique_id: "fas_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "FA #{l}")
  qq = q.quiz_questions.create!(question_data: { question_type: "numerical_question", points_possible: 1, question_text: "n",
                                                 answers: [{ id: 1, numerical_answer_type: "exact_answer", exact: 5, margin: 0, weight: 100 }] })
  q.generate_quiz_data
  q.publish!
  qs = q.generate_submission(s)
  { student: sp.id, qs: qs.id, qq: qq.id, token: qs.validation_token, attempt: qs.attempt }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
