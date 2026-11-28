# frozen_string_literal: true

# Twin courses (in an account defaulting SIS grade export on) for quizzes#new
# with title, due_at and assignment_group_id params.
account = Account.default
def twin(account, l)
  sub = account.sub_accounts.create!(name: "W12 New SIS #{l}")
  sub.settings[:sis_default_grade_export] = { value: true }
  sub.save!
  c = Course.create!(name: "W12 New #{l}", account: sub, workflow_state: "available")
  t = User.create!(name: "NT #{l}")
  p = t.pseudonyms.create!(unique_id: "nt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  g = c.assignment_groups.create!(name: "G #{l}")
  { course: c.id, teacher: p.id, group: g.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
