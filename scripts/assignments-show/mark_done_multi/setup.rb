# frozen_string_literal: true
# Twin courses: an assignment in a module with a must_mark_done requirement
# (#show's mark-as-done button / CONTEXT_MODULE_ITEM).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "mkd_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("MKD Teacher", "t", tag)
s1 = mk("MKD Student", "s1", tag)
s2 = mk("MKD Done", "s2", tag)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "MKD", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "MKD Essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  plain = course.assignments.create!(title: "MKD Plain", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  mod = course.context_modules.create!(name: "MKD Module")
  item = mod.add_item(type: "assignment", id: asg.id)
  item2 = mod.add_item(type: "assignment", id: plain.id)
  mod.completion_requirements = { item.id => { type: "must_mark_done" }, item2.id => { type: "must_submit" } }
  mod.save!
  mod2 = course.context_modules.create!(name: "MKD Module 2")
  mod2.add_item(type: "assignment", id: asg.id)
  mod2.publish
  mod.publish
  item.context_module_action(s2, :done)
  out[side] = { course: course.id, rog: course.root_outcome_group.id, asg: asg.id, plain: plain.id, mod: mod.id, item: item.id, item2: item2.id, group: asg.assignment_group_id,
                teacher: teacher.pseudonym.id, s1: s1.pseudonym.id, s2: s2.pseudonym.id, s1_user: s1.id, s2_user: s2.id, dsec: course.default_section.id,
                sa1: asg.submissions.find_by(user: s1).id, sa2: asg.submissions.find_by(user: s2).id,
                sp1: plain.submissions.find_by(user: s1).id, sp2: plain.submissions.find_by(user: s2).id }
end
puts "FIXTURES=" + JSON.generate(out)
