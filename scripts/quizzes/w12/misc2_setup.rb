# frozen_string_literal: true

# Twin quizzes with a graded attempt, for edit's unsaved title/due_at params
# and the headless quiz_submissions#update redirect.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 Misc2 #{l}", account:, workflow_state: "available")
  t = mk(account, "M2T #{l}")
  s = mk(account, "M2S #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Misc2 #{l}", quiz_type: "assignment", due_at: Time.zone.parse("2030-04-01 10:00:00"))
  q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                         question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  q.generate_quiz_data
  q.publish!
  qs = q.generate_submission(s)
  qs.submission_data = { "question_#{q.quiz_questions.first.id}" => "2" }
  qs.save!
  Quizzes::SubmissionGrader.new(qs).grade_submission
  { course: c.id, quiz: q.id, qs: qs.id, qq: q.quiz_questions.first.id, teacher: t.pseudonyms.first.id, version: qs.reload.version_number,
    student: s.pseudonyms.first.id, user: s.id, submission: qs.submission_id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
