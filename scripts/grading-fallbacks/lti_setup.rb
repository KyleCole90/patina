# Seeds canvas_test_$SLOT for gate 1 of teacher grades on an LTI 1.3
# assignment (update_line_item_result). Per server: a course with a tool
# assignment (its coupled line item), student 1 with a tool result already,
# student 2 without one, a teacher, and API tokens for teacher and student.
require "json"
tag = SecureRandom.hex(4)
dk = DeveloperKey.create!(name: "LTI grade #{tag}", is_lti_key: true, public_jwk_url: "http://g.example.com/jwks",
                          redirect_uris: ["http://g.example.com/launch"], account: nil)
tool = ContextExternalTool.create!(context: Account.default, name: "G #{tag}", url: "http://g.example.com/launch",
                                   consumer_key: "k", shared_secret: "s", developer_key: dk, lti_version: "1.3", workflow_state: "public")
out = {}
pz = ->(u) { "P:" + (u.pseudonyms.first || u.pseudonyms.create!(unique_id: "g#{u.id}@example.com", account: Account.default)).id.to_s }
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "LTI grade #{side} #{tag}", workflow_state: "available")
  students = (1..2).map { |i| User.create!(name: "G Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  teacher = User.create!(name: "G Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  a = course.assignments.create!(title: "G a", points_possible: 10, submission_types: "external_tool",
                                 external_tool_tag_attributes: { url: tool.url, content: tool }, workflow_state: "published")
  li = a.line_items.first || a.line_items.create!(label: "G a", score_maximum: 10, client_id: dk.global_id, coupled: true,
                                                  resource_link: Lti::ResourceLink.create!(context: a, context_external_tool: tool))
  sub = a.find_or_create_submission(students[0])
  fixed = Time.zone.parse("2026-12-01T12:00:00.123Z")
  res = Lti::Result.create!(line_item: li, user: students[0], submission: sub, result_score: nil, result_maximum: nil, created_at: fixed, updated_at: fixed)
  out[side] = { cname: course.name, course: course.id, a: a.id, li: li.id, res: res.id, us: students[0].id, us2: students[1].id, sub: sub.id,
                sub2: a.find_or_create_submission(students[1]).id, teacher: teacher.id,
                ttok: pz.(teacher), group: a.assignment_group_id, sec: course.default_section.id,
                enr: students[0].enrollments.first.id, enr2: students[1].enrollments.first.id, tenr: teacher.enrollments.first.id, stok: pz.(students[1]) }
end
puts JSON.generate(out)
