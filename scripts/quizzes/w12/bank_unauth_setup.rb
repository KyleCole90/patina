# frozen_string_literal: true

# Twin courses with a question bank a student can't see, for the 401 pages.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 BU #{l}", account:, workflow_state: "available")
  s = User.create!(name: "BS #{l}")
  s.pseudonyms.create!(unique_id: "bs_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  sub = account.sub_accounts.create!(name: "W12 BU Sub #{l}")
  b = c.assessment_question_banks.create!(title: "BU Bank #{l}")
  { course: c.id, sub: sub.id, student: s.pseudonyms.first.id, bank: b.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
