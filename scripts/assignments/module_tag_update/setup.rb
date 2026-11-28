# frozen_string_literal: true
# Twin fixtures (one per server) for assignment writes that sync module tags
# and mark module progressions outdated.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "mtu_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "MTU Teacher", "t", tag)
student = mk(account, "MTU Student", "s", tag)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "MTU #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  asg = course.assignments.create!(title: "Tagged", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  plain = course.assignments.create!(title: "Untagged", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  mod = course.context_modules.create!(name: "M")
  mod.add_item(type: "assignment", id: asg.id)
  mod.evaluate_for(student)
  ContextModule.where(id: mod.id).update_all(updated_at: 1.day.ago)
  out[side] = { course: course.id, asg: asg.id, plain: plain.id, module: mod.id, group: asg.assignment_group_id }
end
puts "MTU_FIXTURES=" + JSON.generate(out)
