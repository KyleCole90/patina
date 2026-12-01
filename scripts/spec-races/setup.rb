# frozen_string_literal: true

# Gate 1 fixtures for the pages the "V2 reload 500ms debounce" fallbacks
# used to proxy: a Modules V2 student who already has progressions (one
# expanded, one collapsed) visiting the modules index, the course home
# (default view modules) and an assignment in a module.
require "json"

account = Account.default
account.enable_feature!(:modules_page_rewrite)
course = Course.create!(name: "Spec Races V2", course_code: "SRV2", account:, default_view: "modules")
course.offer!
course.enable_feature!(:modules_page_rewrite_student_view)

def make_user(name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name.parameterize}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = make_user("Races Teacher")
student, student_p = make_user("Races Student")
_outsider, outsider_p = make_user("Races Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

m1 = course.context_modules.create!(name: "Races Module 1")
m2 = course.context_modules.create!(name: "Races Module 2")
asg = course.assignments.create!(title: "Races Assignment", points_possible: 10, submission_types: "online_text_entry")
asg2 = course.assignments.create!(title: "Races Assignment 2", submission_types: "online_text_entry")
m1.add_item(type: "assignment", id: asg.id)
m2.add_item(type: "assignment", id: asg2.id)
m1.evaluate_for(student).uncollapse!
m2.evaluate_for(student).collapse!

puts({ course: course.id, asg: asg.id, asg2: asg2.id,
       teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id }.to_json)
