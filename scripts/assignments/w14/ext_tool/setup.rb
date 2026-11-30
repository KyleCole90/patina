# frozen_string_literal: true
# Twin courses with two LTI 1.1 tools: API create/update of external tool
# assignments (external_tool_tag_attributes -> the assignment's ContentTag).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "ET Teacher")
teacher.pseudonyms.create!(unique_id: "et_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "ET Student")
student.pseudonyms.create!(unique_id: "et_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "ET", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  t1 = course.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/tool1", domain: "justanexamplenotarealwebsite.com",
                                             shared_secret: "test123", consumer_key: "test123", name: "tool 1")
  t2 = course.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/tool2", domain: "justanexamplenotarealwebsite.com",
                                             shared_secret: "test123", consumer_key: "test123", name: "tool 2")
  a = course.assignments.create!(title: "test2", submission_types: "external_tool")
  a.create_external_tool_tag(url: t1.url)
  a.external_tool_tag.update_attribute(:content_type, "ContextExternalTool")
  b = course.assignments.create!(title: "plain", submission_types: "online_text_entry")
  out[side] = { course: course.id, t1: t1.id, t2: t2.id, a: a.id, b: b.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                group: a.assignment_group_id, tag_a: a.external_tool_tag.id }
end
puts "FIXTURES=" + JSON.generate(out)
