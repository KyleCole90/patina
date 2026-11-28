# Seeds canvas_test_$SLOT: speed_grader with section overrides (same and
# different due dates), viewed by a teacher and an account admin. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
admin, ta = mk(root, "Ada Admin", tag)
root.account_users.create!(user: admin)
studs = (1..3).map { |i| mk(root, "Stu #{i}", tag).first }
course = root.courses.create!(name: "SGO #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
sec = course.course_sections.create!(name: "new section")
course.enroll_student(studs[0], enrollment_state: "active")
course.enroll_student(studs[1], enrollment_state: "active", section: sec)
course.enroll_student(studs[2], enrollment_state: "active")
due = 2.days.ago.change(sec: 0)
mk_asg = lambda do |name, odue, overridden: true|
  a = course.assignments.create!(title: name, due_at: due, submission_types: "online_text_entry,online_upload", workflow_state: "published")
  a.submit_homework(studs[0], submission_type: "online_text_entry", body: "hello!")
  a.submit_homework(studs[1], submission_type: "online_text_entry", body: "hello!")
  next a if odue == :none
  a.assignment_overrides.create! do |o|
    o.set = sec
    o.title = "All"
    o.due_at = odue
    o.due_at_overridden = overridden
  end
  a
end
a1 = mk_asg.call("diff", 2.years.from_now)
a2 = mk_asg.call("same", due + 20.seconds)
a3 = mk_asg.call("not overridden", nil, overridden: false)
a0 = mk_asg.call("control", :none)
# differentiated: only the section override assigns it (one override date, then none)
da = course.assignments.create!(title: "DA", only_visible_to_overrides: true, submission_types: "online_text_entry", workflow_state: "published")
da.assignment_overrides.create!(set: sec, due_at: 3.days.from_now.change(sec: 0), due_at_overridden: true)
da.submit_homework(studs[1], submission_type: "online_text_entry", body: "da")
da2 = course.assignments.create!(title: "DA no date", only_visible_to_overrides: true, submission_types: "online_text_entry", workflow_state: "published")
da2.assignment_overrides.create!(set: sec)
puts({ course: course.id, a1: a1.id, a2: a2.id, a3: a3.id, a0: a0.id, da: da.id, da2: da2.id, s2: studs[1].id, teacher: tt, admin: ta }.to_json)
