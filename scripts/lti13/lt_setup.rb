# Seeds canvas_test_$SLOT for gate 1 of the LTI 1.3 assignment launch
# (assignments#show of an external_tool assignment whose tool is 1.3), as
# assignments_external_tool_spec builds it; one course per server.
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
  key = DeveloperKey.new(account: course.account)
  key.generate_rsa_keypair!
  key.save!
  key.developer_key_account_bindings.first.update!(workflow_state: "on")
  tool = course.context_external_tools.create!(context: course.account, consumer_key: "key", shared_secret: "secret", name: "test tool #{side}",
                                               domain: "https://www.tool.com", url: "https://www.tool.com/launch?deep_link_location=xyz",
                                               lti_version: "1.3", workflow_state: "public", developer_key: key)
  a = course.assignments.create!(title: "LT launch", submission_types: "external_tool", points_possible: 10, workflow_state: "published",
                                 external_tool_tag_attributes: { content: tool, url: tool.url })
  nt = course.assignments.create!(title: "LT new tab", submission_types: "external_tool", points_possible: 5, workflow_state: "published",
                                  description: "<p>described</p>", external_tool_tag_attributes: { content: tool, url: tool.url, new_tab: true })
  out[side] = { course: course.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, o: outsider.pseudonyms.first.id,
                a: a.id, nt: nt.id, tool: tool.id, key: key.global_id,
                ut: teacher.id, us: student.id, uo: outsider.id }
end
puts JSON.generate(out)
