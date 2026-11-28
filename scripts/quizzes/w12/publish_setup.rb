# frozen_string_literal: true

# Twin unpublished graded quizzes with questions, for quizzes_api#update published: true.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 Publish #{l}", account:, workflow_state: "available")
  t = User.create!(name: "PBT #{l}")
  p = t.pseudonyms.create!(unique_id: "pbt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "Publish #{l}", quiz_type: "assignment")
  q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 2,
                                                         question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  q.quiz_questions.create!(position: 2, question_data: { question_name: "TF", question_type: "true_false_question", points_possible: 3,
                                                         question_text: "<p>True?</p>", answers: [{ id: 3, text: "True", weight: 100 }, { id: 4, text: "False", weight: 0 }] })
  q.save!
  { course: c.id, quiz: q.id, teacher: p.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
