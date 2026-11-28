# frozen_string_literal: true

# Twin quizzes with an untaken submission that has no started_at, under quiz log
# auditing, for quiz_submission_events#index.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 Events #{l}", account:, workflow_state: "available")
  c.enable_feature!(:quiz_log_auditing)
  t = User.create!(name: "ET #{l}")
  tp = t.pseudonyms.create!(unique_id: "et_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  s = User.create!(name: "ES #{l}")
  s.pseudonyms.create!(unique_id: "es_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Events #{l}", quiz_type: "assignment")
  q.publish!
  qs = q.quiz_submissions.create!(user: s, workflow_state: "untaken", attempt: 1)
  { course: c.id, quiz: q.id, qs: qs.id, teacher: tp.id, started: qs.started_at.nil? }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
