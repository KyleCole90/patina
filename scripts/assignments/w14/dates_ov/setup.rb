# frozen_string_literal: true
# Twin courses: a graded topic and a plain assignment, each with a section
# override (lock_at only) and an ADHOC override (due_at); dates change without
# assignment_overrides in the params.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DO Teacher")
teacher.pseudonyms.create!(unique_id: "do_t_#{tag}@example.com", account: Account.default)
s1 = User.create!(name: "DO S1"); s1.pseudonyms.create!(unique_id: "do_s1_#{tag}@example.com", account: Account.default)
s2 = User.create!(name: "DO S2"); s2.pseudonyms.create!(unique_id: "do_s2_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DO", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  topic = course.discussion_topics.create!(title: "DO topic", message: "<p>hi</p>", user: teacher)
  asg = course.assignments.build(due_at: Time.utc(2026, 1, 2, 3, 4, 5))
  topic.assignment = asg
  topic.save!
  plain = course.assignments.create!(title: "DO plain", due_at: Time.utc(2026, 2, 2, 3, 4, 5), submission_types: "online_text_entry")
  ovs = []
  [asg, plain].each do |a|
    o = a.assignment_overrides.build(lock_at: Time.utc(2031, 1, 1), lock_at_overridden: true)
    o.set = course.default_section
    o.save!
    o2 = a.assignment_overrides.build(due_at: Time.utc(2031, 5, 6, 7, 0, 0), due_at_overridden: true)
    o2.assignment_override_students.build(user: s2, assignment: a)
    o2.save!
    ovs += [o.id, o2.id]
  end
  plain.submit_homework(s1, body: "x")
  out[side] = { course: course.id, topic: topic.id, asg: asg.id, plain: plain.id, teacher: teacher.pseudonym.id, s1: s1.pseudonym.id,
                group: plain.assignment_group_id, section: course.default_section.id,
                ov1: ovs[0], ov2: ovs[1], ov3: ovs[2], ov4: ovs[3] }
end
puts "FIXTURES=" + JSON.generate(out)
