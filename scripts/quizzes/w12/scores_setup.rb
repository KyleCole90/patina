# frozen_string_literal: true
# Twin courses with completed quiz submissions for the score-update parity gate.
account = Account.default
QD = [
  { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
    answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] },
  { question_name: "ES", question_type: "essay_question", question_text: "<p>Write</p>", points_possible: 5.0, answers: [] }
].freeze
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end
def twin(account, l)
  c = Course.create!(name: "W12 Scores #{l}", account:, workflow_state: "available")
  t = mk(account, "ST #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  studs = 3.times.map { |i| s = mk(account, "SS#{i} #{l}"); c.enroll_student(s, enrollment_state: "active"); s }
  q = c.quizzes.create!(title: "Scores #{l}", quiz_type: "assignment")
  QD.each_with_index { |qd, i| q.quiz_questions.create!(position: i + 1, question_data: qd) }
  q.generate_quiz_data
  q.publish!
  qids = q.quiz_questions.order(:position).pluck(:id)
  subs = studs.map do |s|
    qs = q.generate_submission(s)
    qs.complete!({ "question_#{qids[0]}" => "101", "question_#{qids[1]}" => "essay text" })
    qs.reload
    sub = qs.submission
    ContentParticipation.where(content: sub, user: s).update_all(workflow_state: "read") if sub
    qs.id
  end
  { course: c.id, teacher: t.pseudonyms.first.id, teacher_user: t.id, student: studs[0].pseudonyms.first.id, quiz: q.id, qids:, qs: subs,
    users: studs.map(&:id) }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
