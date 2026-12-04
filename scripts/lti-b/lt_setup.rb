# Gate 1 (lti-b): the LTI 1.3 assignment launch (lti13/lt_setup.rb) with
# developer keys holding AGS and NRPS scopes, so the launch carries the
# AGS endpoint (with its lineitem) and names-and-roles claims; one course
# per server. "nt" uses a key with AGS scopes only, in another order.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "lt_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("Lt Teacher", "t")
  student = mk.call("Doe, Jane", "s")
  outsider = mk.call("Lt Outsider", "o")
  course = Account.default.courses.create!(name: "LT #{tag}", course_code: "LT-#{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  mkkey = lambda do |scopes|
    key = DeveloperKey.new(account: course.account, scopes:)
    key.generate_rsa_keypair!
    key.save!
    key.developer_key_account_bindings.first.update!(workflow_state: "on")
    key
  end
  key = mkkey.call(%w[https://purl.imsglobal.org/spec/lti-ags/scope/lineitem https://purl.imsglobal.org/spec/lti-ags/scope/score
                      https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly https://canvas.instructure.com/lti/public_jwk/scope/update])
  key2 = mkkey.call(%w[https://purl.imsglobal.org/spec/lti-ags/scope/score https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly])
  mktool = lambda do |k, name|
    course.context_external_tools.create!(context: course.account, consumer_key: "key", shared_secret: "secret", name:,
                                          domain: "https://www.tool.com", url: "https://www.tool.com/launch?deep_link_location=xyz",
                                          lti_version: "1.3", workflow_state: "public", developer_key: k)
  end
  tool = mktool.call(key, "test tool #{side}")
  tool2 = mktool.call(key2, "test tool #{side}")
  a = course.assignments.create!(title: "LT launch", submission_types: "external_tool", points_possible: 10, workflow_state: "published",
                                 external_tool_tag_attributes: { content: tool, url: tool.url })
  nt = course.assignments.create!(title: "LT new tab", submission_types: "external_tool", points_possible: 5, workflow_state: "published",
                                  description: "<p>described</p>", external_tool_tag_attributes: { content: tool2, url: tool2.url, new_tab: true })
  out[side] = { course: course.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, o: outsider.pseudonyms.first.id,
                a: a.id, nt: nt.id, tool: tool.id, key: key.global_id, tool2: tool2.id, key2: key2.global_id,
                li: a.line_items.first&.id, li2: nt.line_items.first&.id,
                ut: teacher.id, us: student.id, uo: outsider.id }
end
puts JSON.generate(out)
