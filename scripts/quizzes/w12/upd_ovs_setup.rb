# frozen_string_literal: true

# Twin graded quizzes for quizzes#update with quiz[assignment_overrides].
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 UO #{l}", account:, workflow_state: "available")
  t = mk(account, "UT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  sec = c.course_sections.create!(name: "Sec #{l}")
  studs = (0..1).map { |i| mk(account, "US#{i} #{l}") }
  c.enroll_student(studs[0], enrollment_state: "active")
  c.enroll_student(studs[1], enrollment_state: "active", section: sec)
  qs = {}
  %w[create update clear].each do |k|
    q = c.quizzes.create!(title: "UO #{k} #{l}", quiz_type: "assignment", due_at: Time.zone.parse("2026-12-20 12:00"))
    q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
    q.generate_quiz_data
    q.publish!
    if k != "create"
      o = q.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.zone.parse("2026-12-22 12:00"), due_at_overridden: true)
      o.assignment_override_students.create!(user: studs[0])
    end
    qs[k] = q.id
  end
  { course: c.id, teacher: t.pseudonyms.first.id, quizzes: qs, students: studs.map(&:id), section: sec.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
