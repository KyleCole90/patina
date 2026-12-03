# frozen_string_literal: true
# Wave 16 gate 1 for GetProgressOverview with several course ids: names that
# need numeric ICU collation, a nickname, an unreadable course, equal names.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16 PO #{name}")
  p = u.pseudonyms.create!(unique_id: "w16_po_#{name.downcase}_#{tag}", account: root)
  [u, p]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
observer, obp = mk.call("Observer")
courses = ["Course 10 #{tag}", "course 9 #{tag}", "Course 9 #{tag}", "Äpfel #{tag}", "Zeta #{tag}"].map do |n|
  c = Course.create!(name: n, course_code: "PO", account: root, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
  a = c.assignments.create!(title: "missing", points_possible: 10, submission_types: "online_text_entry", due_at: 3.days.ago)
  c.assignments.create!(title: "upcoming", points_possible: 10, submission_types: "online_text_entry", due_at: 3.days.from_now)
  a.grade_student(student, grade: "5", grader: teacher) if n.start_with?("Zeta")
  c
end
twin = ["Twin #{tag}", "Twin #{tag}"].map do |n|
  c = Course.create!(name: n, account: root, workflow_state: "available")
  c.enroll_student(student, enrollment_state: "active")
  c
end
outsider, op = mk.call("Outsider")
hidden = Course.create!(name: "Hidden #{tag}", account: root, workflow_state: "available")
student.set_preference(:course_nicknames, courses[4].id, "Alpha nick #{tag}")
puts(JSON.generate({
  course_ids: courses.map(&:id), twin_ids: twin.map(&:id), hidden_id: hidden.id,
  student_id: student.id, teacher_pid: tp.id, student_pid: sp.id, observer_pid: obp.id, outsider_pid: op.id
}))
