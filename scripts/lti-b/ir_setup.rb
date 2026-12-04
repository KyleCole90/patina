# Gate 1 (lti-b): modules item_redirect for an external tool (LTI 1.1) item:
# a published item, an unpublished one, and one from another course; a
# teacher, a student, an outsider and a logged-out viewer. One course pair
# per server.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "ir_#{key}_#{side}_#{tag}@example.com", account: Account.default, password: "asdfasdf", password_confirmation: "asdfasdf")
    u
  end
  teacher = mk.call("Ir Teacher", "t")
  student = mk.call("Ir Student", "s")
  outsider = mk.call("Ir Outsider", "o")
  course = Account.default.courses.create!(name: "IR #{tag}", workflow_state: "available")
  other = Account.default.courses.create!(name: "IR other #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  tool = course.context_external_tools.create!(name: "ir tool", consumer_key: "key", shared_secret: "secret", url: "https://www.tool.com/launch")
  otool = other.context_external_tools.create!(name: "ir tool", consumer_key: "key", shared_secret: "secret", url: "https://www.tool.com/launch")
  m = course.context_modules.create!(name: "IR module")
  pub = m.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Published tool")
  pub.publish!
  unpub = m.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Unpublished tool")
  unpub.update!(workflow_state: "unpublished") unless unpub.unpublished?
  om = other.context_modules.create!(name: "other module")
  oitem = om.add_item(type: "context_external_tool", id: otool.id, url: otool.url, title: "Other tool")
  oitem.publish!
  out[side] = { course: course.id, other: other.id, pub: pub.id, unpub: unpub.id, oitem: oitem.id, m: m.id, tool: tool.id,
                t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, o: outsider.pseudonyms.first.id,
                ut: teacher.id, us: student.id, uo: outsider.id }
end
puts JSON.generate(out)
