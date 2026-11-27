# frozen_string_literal: true

# Gate 1 fixture for GetProgressOverview: a student with graded, submitted,
# missing and upcoming work; an observer of that student; an outsider.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 PO #{name}")
  p = u.pseudonyms.create!(unique_id: "w12_po_#{name.downcase}_#{tag}", account: root)
  [u, p]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
observer, obp = mk.call("Observer")
_outsider, op = mk.call("Outsider")
course = Course.create!(name: "W12 Progress #{tag}", course_code: "PO#{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

graded = course.assignments.create!(title: "graded", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.ago)
graded.submit_homework(student, submission_type: "online_text_entry", body: "x")
graded.grade_student(student, grade: "8", grader: teacher)
submitted = course.assignments.create!(title: "submitted", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.from_now)
submitted.submit_homework(student, submission_type: "online_text_entry", body: "x")
course.assignments.create!(title: "missing", points_possible: 10, submission_types: "online_text_entry", due_at: 3.days.ago)
course.assignments.create!(title: "upcoming", points_possible: 10, submission_types: "online_text_entry", due_at: 3.days.from_now)
excused = course.assignments.create!(title: "excused", points_possible: 10, submission_types: "online_text_entry", due_at: 1.day.ago)
excused.grade_student(student, excused: true, grader: teacher)

File.write(ARGV[0], JSON.pretty_generate({
  course_id: course.id, student_id: student.id, teacher_pid: tp.id,
  student_pid: sp.id, observer_pid: obp.id, outsider_pid: op.id
}))
