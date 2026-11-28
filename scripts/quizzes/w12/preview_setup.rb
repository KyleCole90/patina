# frozen_string_literal: true
# Twin courses for the teacher preview parity gate (take, backup, record_answer, submit).
account = Account.default
QS = [
  { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
    answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] },
  { question_name: "SA", question_type: "short_answer_question", question_text: "<p>Say</p>", points_possible: 1.0,
    answers: [{ id: 301, text: "hello", weight: 100 }] }
].freeze
def twin(account, l)
  c = Course.create!(name: "W12 Preview #{l}", account:, workflow_state: "available")
  t = User.create!(name: "PT #{l}")
  p = t.pseudonyms.create!(unique_id: "pt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  mk = lambda do |title, opts|
    q = c.quizzes.create!({ title:, quiz_type: "assignment" }.merge(opts))
    QS.each_with_index { |qd, i| q.quiz_questions.create!(position: i + 1, question_data: qd) }
    q.generate_quiz_data
    q.publish!
    q
  end
  all = mk.("All #{l}", {})
  one = mk.("One #{l}", { one_question_at_a_time: true })
  { course: c.id, teacher: p.id, user: t.id, all: all.id, one: one.id,
    all_q: all.quiz_questions.order(:position).pluck(:id), one_q: one.quiz_questions.order(:position).pluck(:id) }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
