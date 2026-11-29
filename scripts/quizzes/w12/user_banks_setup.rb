# frozen_string_literal: true

# Twin teachers with bookmarked question banks, for /users/:id/question_banks.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 UB #{l}", account:, workflow_state: "available")
  t = User.create!(name: "UBT #{l}")
  t.pseudonyms.create!(unique_id: "ubt_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  b1 = c.assessment_question_banks.create!(title: "UB Zeta #{l}")
  b2 = c.assessment_question_banks.create!(title: "UB Alpha #{l}")
  b2.assessment_questions.create!(question_data: { question_type: "essay_question", question_text: "x", points_possible: 1 })
  c.assessment_question_banks.create!(title: "UB Unmarked #{l}")
  [b1, b2].each { |b| b.bookmark_for(t) }
  u2 = User.create!(name: "UBN #{l}")
  u2.pseudonyms.create!(unique_id: "ubn_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  { user: t.id, teacher: t.pseudonyms.first.id, empty_user: u2.id, empty: u2.pseudonyms.first.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
