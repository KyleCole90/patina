# frozen_string_literal: true

# Twin courses for quizzes_api create/update with HTML descriptions.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 ApiDesc #{l}", account:, workflow_state: "available")
  t = User.create!(name: "ADT #{l}")
  p = t.pseudonyms.create!(unique_id: "adt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "ApiDesc #{l}", quiz_type: "assignment")
  f = Attachment.create!(context: c, filename: "pic.png", uploaded_data: StringIO.new("png"), content_type: "image/png")
  { course: c.id, quiz: q.id, teacher: p.id, file: f.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
