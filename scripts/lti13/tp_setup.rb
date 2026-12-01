# Seeds canvas_test_$SLOT for gate 1 of lti/tool_proxy#accept_update: tool
# proxies whose update_payload lacks a tool_consumer_profile (Rails raises),
# one with no pending update, a refused student, and an account proxy.
require "json"
tag = SecureRandom.hex(4)
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "tp_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk.call("TP Teacher", "t")
student = mk.call("TP Student", "s")
admin = mk.call("TP Admin", "a")
course = Account.default.courses.create!(name: "TP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
sub = Account.default.sub_accounts.create!(name: "TP sub #{tag}")
sub.account_users.create!(user: admin)
pf = Lti::ProductFamily.where(vendor_code: "123", product_code: "abc", root_account: Account.default).first_or_create!(vendor_name: "acme", developer_key: nil)
mk_tp = lambda do |ctx, payload|
  tp = Lti::ToolProxy.create!(shared_secret: "shared_secret", guid: SecureRandom.uuid, product_version: "1.0beta", lti_version: "LTI-2p0",
                              workflow_state: "active", raw_data: "some raw data", name: "TP", context: ctx, product_family: pf)
  tp.update_attribute(:update_payload, { acknowledgement_url: "http://awesome.dev/face.html", payload: { tool_proxy_guid: tp.guid } }) if payload
  tp.id
end
out = { course: course.id, sub: sub.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, a: admin.pseudonyms.first.id }
%w[rails rust].each do |side|
  out[side] = { bad: mk_tp.call(course, true), none: mk_tp.call(course, false), refused: mk_tp.call(course, true), acct: mk_tp.call(sub, true) }
end
puts JSON.generate(out)
