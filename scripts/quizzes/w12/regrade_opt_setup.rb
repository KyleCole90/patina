# frozen_string_literal: true

# Twin published quizzes with a taken submission, for a question update with regrade_option.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 RO #{l}", account:, workflow_state: "available")
  t = mk(account, "RT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  s = mk(account, "RS #{l}")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "RO #{l}", quiz_type: "assignment")
  qq = q.quiz_questions.create!(question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1, question_text: "<p>Pick</p>",
                                                 answers: [{ id: 11, text: "A", weight: 100 }, { id: 12, text: "B", weight: 0 }] })
  q.generate_quiz_data
  q.publish!
  sub = q.generate_submission(s)
  sub.submission_data = { "question_#{qq.id}" => "12" }
  sub.save!
  Quizzes::SubmissionGrader.new(sub).grade_submission
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id, qq: qq.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
