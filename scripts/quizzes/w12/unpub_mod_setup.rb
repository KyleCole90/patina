# frozen_string_literal: true

# Twin quizzes in an unpublished module (one also in a published module), for a
# student's quiz show, API show and API index lock info.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 UM #{l}", account:, workflow_state: "available")
  s = User.create!(name: "UMS #{l}")
  sp = s.pseudonyms.create!(unique_id: "ums_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  only = c.quizzes.create!(title: "UM only #{l}")
  only.publish!
  both = c.quizzes.create!(title: "UM both #{l}")
  both.publish!
  hidden = c.context_modules.create!(name: "Hidden #{l}")
  hidden.add_item(type: "quiz", id: only.id)
  hidden.add_item(type: "quiz", id: both.id)
  hidden.unpublish!
  open = c.context_modules.create!(name: "Open #{l}")
  open.add_item(type: "quiz", id: both.id)
  { course: c.id, student: sp.id, user: s.id, only: only.id, both: both.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
