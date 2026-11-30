# frozen_string_literal: true
# Gate 1 fixtures: a quiz_lti assignment (Quizzes 2 tool), and a module tool
# item whose url only matches its tool by host.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ql_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk.call("QL Teacher", "t")
student = mk.call("QL Student", "s")
outsider = mk.call("QL Out", "o")
course = Account.default.courses.create!(name: "QL", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.root_account.enable_feature!(:quizzes_next)
course.enable_feature!(:quizzes_next)
course.require_assignment_group
course.context_external_tools.create!(name: "Quizzes.Next", consumer_key: "test123", shared_secret: "test123",
                                      tool_id: "Quizzes 2", url: "http://localhost:3000/quizzes_next")
q = course.assignments.create!(title: "LTI quiz", workflow_state: "published")
q.quiz_lti!
q.save!
tool = course.context_external_tools.create!(name: "WHAT", consumer_key: "what", shared_secret: "what", url: "http://what.example.org")
m = course.context_modules.create!(name: "M1")
item = m.add_item(title: "External_tool", type: "external_tool", id: tool.id, url: "http://what.example.org/A")
item.publish!
puts "FIXTURES=" + JSON.generate(course: course.id, q: q.id, item: item.id, t: teacher.pseudonym.id,
                                 s: student.pseudonym.id, o: outsider.pseudonym.id)
