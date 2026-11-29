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
  # a sub-account that requires due dates for SIS: its course takes the "req" quiz
  sub = account.sub_accounts.create!(name: "W12 UO SIS #{l}")
  sub.settings[:sis_syncing] = { value: true }
  sub.settings[:sis_require_assignment_due_date] = { value: true }
  sub.save!
  sub.enable_feature!(:new_sis_integrations)
  rc = Course.create!(name: "W12 UO REQ #{l}", account: sub, workflow_state: "available")
  t = mk(account, "UT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  rc.enroll_teacher(t, enrollment_state: "active")
  sec = c.course_sections.create!(name: "Sec #{l}")
  studs = (0..1).map { |i| mk(account, "US#{i} #{l}") }
  c.enroll_student(studs[0], enrollment_state: "active")
  c.enroll_student(studs[1], enrollment_state: "active", section: sec)
  studs.each { |st| rc.enroll_student(st, enrollment_state: "active") }
  qs = {}
  %w[create update clear sis sis_nodue].each do |k|
    q = c.quizzes.create!(title: "UO #{k} #{l}", quiz_type: "assignment", due_at: Time.zone.parse("2026-12-20 12:00"))
    q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
    q.generate_quiz_data
    q.publish!
    q.assignment.update!(post_to_sis: true) if k.start_with?("sis")
    if %w[update clear].include?(k)
      o = q.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.zone.parse("2026-12-22 12:00"), due_at_overridden: true)
      o.assignment_override_students.create!(user: studs[0])
    end
    qs[k] = q.id
  end
  rq = rc.quizzes.create!(title: "UO req #{l}", quiz_type: "assignment", due_at: Time.zone.parse("2026-12-20 12:00"))
  rq.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
  rq.generate_quiz_data
  rq.publish!
  rq.assignment.update!(post_to_sis: true)
  { req_course: rc.id, req_quiz: rq.id, course: c.id, teacher: t.pseudonyms.first.id, quizzes: qs, students: studs.map(&:id), section: sec.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
