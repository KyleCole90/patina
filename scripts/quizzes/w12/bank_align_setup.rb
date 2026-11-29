# frozen_string_literal: true

# Twin course question banks aligned to course outcomes, for question_banks#update with alignments.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 BA #{l}", account:, workflow_state: "available")
  t = User.create!(name: "BT #{l}")
  t.pseudonyms.create!(unique_id: "bt_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  group = c.root_outcome_group
  outs = (1..2).map do |i|
    o = c.created_learning_outcomes.create!(title: "Outcome #{i} #{l}", description: "<p>d#{i}</p>",
                                            rubric_criterion: { mastery_points: 3, ratings: [{ points: 5, description: "Exceeds" }, { points: 3, description: "Meets" }] })
    group.add_outcome(o)
    o
  end
  banks = (1..3).map { |i| c.assessment_question_banks.create!(title: "Bank #{i} #{l}") }
  # bank 2 starts aligned to outcome 1, bank 3 to both
  outs[0].align(banks[1], c, mastery_score: 0.6)
  outs.each { |o| o.align(banks[2], c, mastery_score: 0.7) }
  { course: c.id, teacher: t.pseudonyms.first.id, outcomes: outs.map(&:id), banks: banks.map(&:id) }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
