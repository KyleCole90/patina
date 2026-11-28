# frozen_string_literal: true

# Twin two-attempt quizzes whose student finished attempt 1, for the
# quiz_submissions API create (a retry).
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 Retry #{l}", account:, workflow_state: "available")
  s = User.create!(name: "RS #{l}")
  sp = s.pseudonyms.create!(unique_id: "rs_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Retry #{l}", quiz_type: "assignment", allowed_attempts: 2)
  q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                         question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  q.generate_quiz_data
  q.publish!
  qs = q.generate_submission(s)
  qs.submission_data = { "question_#{q.quiz_questions.first.id}" => "2" }
  qs.save!
  Quizzes::SubmissionGrader.new(qs).grade_submission
  { course: c.id, quiz: q.id, qs: qs.id, student: sp.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
