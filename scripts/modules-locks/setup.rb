# frozen_string_literal: true
# Gate 1 fixture: assignments locked by module prerequisites / sequential progress.
require "json"

Account.default.enable_feature!(:assignments_2_student)
course = Course.create!(name: "Lock Course", account: Account.default)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}_#{SecureRandom.hex(3)}@x.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("lteacher")
student, student_p = mk("lstudent")
observer, observer_p = mk("lobserver")
outsider, outsider_p = mk("loutsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

a1 = course.assignments.create!(title: "first", submission_types: "online_text_entry", points_possible: 5)
a2 = course.assignments.create!(title: "second", submission_types: "online_text_entry", points_possible: 5)
a3 = course.assignments.create!(title: "prereq-gated", submission_types: "online_text_entry", points_possible: 5)
a4 = course.assignments.create!(title: "two-tags", submission_types: "online_text_entry", points_possible: 5)
m1 = course.context_modules.create!(name: "Seq")
t1 = m1.add_item(type: "assignment", id: a1.id)
t2 = m1.add_item(type: "assignment", id: a2.id)
m1.completion_requirements = { t1.id => { type: "must_submit" }, t2.id => { type: "must_submit" } }
m1.require_sequential_progress = true
m1.save!
m2 = course.context_modules.create!(name: "Gated")
m2.add_item(type: "assignment", id: a3.id)
m2.add_item(type: "assignment", id: a4.id)
m2.prerequisites = "module_#{m1.id}"
m2.save!
m3 = course.context_modules.create!(name: "Open")
t4 = m3.add_item(type: "assignment", id: a4.id)
m3.completion_requirements = { t4.id => { type: "must_view" } }
m3.save!

puts({ course: course.id, a1: a1.id, a2: a2.id, a3: a3.id, a4: a4.id,
       teacher_p: teacher_p.id, student_p: student_p.id, observer_p: observer_p.id,
       outsider_p: outsider_p.id, student: student.id }.to_json)
