# Seeds canvas_test_$SLOT for gate 1 of assignments#show with active asset
# processors: per server, a 1.3 tool whose EULA is enabled and whose key has
# the EULA user scope, one assignment with two processors of that tool, a
# student who hasn't accepted, one who has, and a teacher.
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:lti_asset_processor)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "ap_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("Ap Teacher", "t")
  pending = mk.call("Ap Pending", "s")
  accepted = mk.call("Ap Accepted", "a")
  course = Account.default.courses.create!(name: "AP #{tag}", course_code: "AP-#{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(pending, enrollment_state: "active")
  course.enroll_student(accepted, enrollment_state: "active")
  key = DeveloperKey.create!(account: course.account, scopes: ["https://purl.imsglobal.org/spec/lti/scope/eula/user"])
  key.developer_key_account_bindings.first.update!(workflow_state: "on")
  tool = course.context_external_tools.create!(name: "AP tool #{side}", consumer_key: "k", shared_secret: "s", url: "https://ap.example.com/launch",
                                               domain: "ap.example.com", lti_version: "1.3", developer_key: key)
  tool.settings["message_settings"] = [{ "type" => "LtiEulaRequest", "enabled" => true, "target_link_uri" => "https://ap.example.com/eula" }]
  tool.save!
  a = course.assignments.create!(title: "AP asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  2.times { |i| Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, url: tool.url, title: "AP #{i}", text: "text") }
  plain = course.assignments.create!(title: "AP plain", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  Lti::AssetProcessorEulaAcceptance.create!(user: accepted, context_external_tool: tool, accepted: true, timestamp: Time.zone.now, root_account: Account.default)
  out[side] = { course: course.id, a: a.id, plain: plain.id, tool: tool.id, t: teacher.pseudonyms.first.id, s: pending.pseudonyms.first.id,
                acc: accepted.pseudonyms.first.id, ut: teacher.id, us: pending.id, ua: accepted.id }
end
puts JSON.generate(out)
