# frozen_string_literal: true

# Twin graded quizzes (one per delete format) for the web quizzes#destroy gate.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 Destroy #{l}", account:, workflow_state: "available")
  t = mk(account, "DT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  2.times { |i| c.enroll_student(mk(account, "DS#{i} #{l}"), enrollment_state: "active") }
  keep = c.assignments.create!(title: "Keep #{l}", points_possible: 10, submission_types: "online_text_entry")
  keep.grade_student(c.students.first, grade: 5, grader: t)
  quizzes = %w[html json].map do |f|
    q = c.quizzes.create!(title: "Gone #{f} #{l}", quiz_type: "assignment", points_possible: 5, due_at: 2.days.from_now)
    q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 5, question_text: "x" })
    q.generate_quiz_data
    q.publish!
    q.id
  end
  { course: c.id, teacher: t.pseudonyms.first.id, quizzes: }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
