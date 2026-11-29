# Seeds canvas_test_$SLOT: course grading periods read without a login.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
t = User.create!(name: "Gp Teacher #{tag}")
tp = root.pseudonyms.create!(user: t, unique_id: "gpt-#{tag}").id
priv = root.courses.create!(name: "GP private #{tag}", workflow_state: "available")
pub = root.courses.create!(name: "GP public #{tag}", workflow_state: "available", is_public: true)
[priv, pub].each do |c|
  c.enroll_teacher(t, enrollment_state: "active")
  g = c.grading_period_groups.create!(title: "G #{c.id}")
  g.grading_periods.create!(title: "Q1", start_date: Time.zone.parse("2026-01-01"), end_date: Time.zone.parse("2026-03-31"), close_date: Time.zone.parse("2026-04-07"))
  g.grading_periods.create!(title: "Q2", start_date: Time.zone.parse("2026-04-01"), end_date: Time.zone.parse("2026-12-31"))
end
puts({ root: root.id, priv: priv.id, pub: pub.id, priv_gp: priv.grading_periods.first.id, pub_gp: pub.grading_periods.first.id, t: tp }.to_json)
