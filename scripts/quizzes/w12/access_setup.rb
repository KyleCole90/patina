# frozen_string_literal: true
# Twin courses with an access-code quiz for the take/submit parity gate.
account = Account.default
def mk(account, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end
def twin(account, l)
  c = Course.create!(name: "W12 Access #{l}", account:, workflow_state: "available")
  s = mk(account, "AStud #{l}")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Coded #{l}", quiz_type: "assignment", access_code: "sesame")
  q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 1.0,
                                                          answers: [{ id: 11, text: "A", weight: 100 }, { id: 12, text: "B", weight: 0 }] })
  q.generate_quiz_data
  q.publish!
  { course: c.id, student: s.pseudonyms.first.id, user: s.id, quiz: q.id, qq: q.quiz_questions.first.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
