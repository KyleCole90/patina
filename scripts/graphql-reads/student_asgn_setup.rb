# frozen_string_literal: true

# Gate 1 fixture for GetStudentAssignment: past-locked, future-locked,
# prerequisite-locked and open assignments, with a graded, commented submission.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 SA #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_sa_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
other, op = mk.call("Other")
course = Course.create!(name: "W12 SA #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
ag = course.assignment_groups.create!(name: "SA Group")
mkasg = ->(h) { course.assignments.create!({ assignment_group: ag, points_possible: 10, submission_types: "online_text_entry" }.merge(h)) }
past = mkasg.call(title: "past", due_at: 5.days.ago, unlock_at: 10.days.ago, lock_at: 3.days.ago, description: "<p>Past desc</p>")
future = mkasg.call(title: "future", due_at: 5.days.from_now, unlock_at: 3.days.from_now, lock_at: 10.days.from_now, description: "hidden desc")
open = mkasg.call(title: "open", description: "<p>Hello <strong>world</strong></p>", allowed_attempts: 2, due_at: 2.days.ago)
pre = mkasg.call(title: "prereq")
locked = mkasg.call(title: "prereq locked", description: "locked desc")
m1 = course.context_modules.create!(name: "First Module")
m2 = course.context_modules.create!(name: "Second Module")
t = m1.add_item(type: "assignment", id: pre.id)
m2.add_item(type: "assignment", id: locked.id)
m1.update!(completion_requirements: [{ id: t.id, type: "must_submit" }])
m2.update!(prerequisites: [{ id: m1.id, name: m1.name, type: "context_module" }])
open.submit_homework(student, submission_type: "online_text_entry", body: "")
open.grade_student(student, grade: "8", grader: teacher)
open.add_submission_comment(student, author: teacher, comment: "nice")
sub = ->(a) { a.submissions.find_by(user: student) }
File.write(ARGV[0], JSON.generate({
  student_pid: sp.id, other_pid: op.id, teacher_pid: tp.id,
  cases: { past: [past.id, sub.call(past).id], future: [future.id, sub.call(future).id],
           open: [open.id, sub.call(open).id], locked: [locked.id, sub.call(locked).id] }
}))
