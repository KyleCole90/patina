# frozen_string_literal: true

# Twin published graded quizzes with enrolled students, for classic
# quizzes#update date changes (cached due dates, smart alerts, versions).
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 UpdDates #{l}", account:, workflow_state: "available")
  t = mk(account, "UDT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  2.times { |i| c.enroll_student(mk(account, "UDS#{i} #{l}"), enrollment_state: "active") }
  quizzes = (1..4).map do |i|
    q = c.quizzes.create!(title: "UD#{i} #{l}", quiz_type: "assignment", due_at: Time.zone.parse("2030-03-10 12:00:00"), lock_at: Time.zone.parse("2030-03-12 12:00:00"))
    q.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1,
                                                           question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
    q.generate_quiz_data
    q.publish!
    q.id
  end
  { course: c.id, teacher: t.pseudonyms.first.id, quizzes: }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
