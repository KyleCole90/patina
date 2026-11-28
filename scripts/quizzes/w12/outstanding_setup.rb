# frozen_string_literal: true

# Twin timed quizzes with a student's attempt that ran out of time with
# backed-up answers, for outstanding_quiz_submissions#grade.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 Outstanding #{l}", account:, workflow_state: "available")
  t = mk(account, "OT #{l}")
  s = mk(account, "OS #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Outstanding #{l}", quiz_type: "assignment", time_limit: 5)
  2.times do |i|
    q.quiz_questions.create!(position: i + 1, question_data: { question_name: "Q#{i}", question_type: "multiple_choice_question", points_possible: 1,
                                                               question_text: "<p>Pick</p>", answers: [{ id: 1 + (i * 2), text: "A", weight: 100 }, { id: 2 + (i * 2), text: "B", weight: 0 }] })
  end
  q.generate_quiz_data
  q.publish!
  qq = q.quiz_questions.order(:position).to_a
  qs = q.generate_submission(s)
  qs.update!(started_at: 20.minutes.ago, end_at: 15.minutes.ago,
             submission_data: { "question_#{qq[0].id}" => "1", "attempt" => 1 })
  { course: c.id, quiz: q.id, qs: qs.id, teacher: t.pseudonyms.first.id, assignment: q.assignment_id, user: s.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
