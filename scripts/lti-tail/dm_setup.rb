# Seeds canvas_test_$SLOT for gate 1 of lti/tool_proxy#dismiss_update: tool
# proxies whose pending update acknowledges at a reachable host, an
# unresolvable one, a blocked (private) one, none, or has no update at all.
require "json"
tag = SecureRandom.hex(4)
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "dm_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk.call("DM Teacher", "t")
student = mk.call("DM Student", "s")
admin = mk.call("DM Admin", "a")
course = Account.default.courses.create!(name: "DM #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
sub = Account.default.sub_accounts.create!(name: "DM sub #{tag}")
sub.account_users.create!(user: admin)
pf = Lti::ProductFamily.where(vendor_code: "123", product_code: "abc", root_account: Account.default).first_or_create!(vendor_name: "acme", developer_key: nil)
mk_tp = lambda do |ctx, ack|
  tp = Lti::ToolProxy.create!(shared_secret: "shared_secret", guid: SecureRandom.uuid, product_version: "1.0beta", lti_version: "LTI-2p0",
                              workflow_state: "active", raw_data: "some raw data", name: "TP", context: ctx, product_family: pf)
  case ack
  when :none then nil
  when :nokey then tp.update_attribute(:update_payload, { payload: { tool_proxy_guid: tp.guid } })
  else tp.update_attribute(:update_payload, { acknowledgement_url: ack, payload: { tool_proxy_guid: tp.guid } })
  end
  tp.id
end
out = { course: course.id, sub: sub.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, a: admin.pseudonyms.first.id }
%w[rails rust].each do |side|
  out[side] = { ok: mk_tp.call(course, "http://awesome.dev/face.html"), unres: mk_tp.call(course, "http://dm-#{tag}.invalid/ack"),
                blocked: mk_tp.call(course, "http://127.0.0.1:9/ack"), nokey: mk_tp.call(course, :nokey), none: mk_tp.call(course, :none),
                refused: mk_tp.call(course, "http://awesome.dev/face.html"), acct: mk_tp.call(sub, "http://awesome.dev/face.html"),
                anon: mk_tp.call(course, "http://awesome.dev/face.html") }
end
puts JSON.generate(out)
