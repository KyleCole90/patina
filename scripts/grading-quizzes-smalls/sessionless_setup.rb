# Seeds canvas_test_$SLOT: sessionless assessment launches with bad assignment ids.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
t = User.create!(name: "Sl Teacher #{tag}")
tp = root.pseudonyms.create!(user: t, unique_id: "slt-#{tag}").id
s = User.create!(name: "Sl Student #{tag}")
sp = root.pseudonyms.create!(user: s, unique_id: "sls-#{tag}").id
c = root.courses.create!(name: "SL #{tag}", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
tool = c.context_external_tools.create!(name: "SL tool", consumer_key: "k", shared_secret: "s", url: "https://sl.example.com/launch")
puts({ root: root.id, c: c.id, tool: tool.id, t: tp, s: sp }.to_json)
