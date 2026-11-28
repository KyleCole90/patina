# frozen_string_literal: true

# Twin courses for quizzes_api create/update with HTML descriptions.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 ApiDesc #{l}", account:, workflow_state: "available")
  t = User.create!(name: "ADT #{l}")
  p = t.pseudonyms.create!(unique_id: "adt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "ApiDesc #{l}", quiz_type: "assignment")
  { course: c.id, quiz: q.id, teacher: p.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
