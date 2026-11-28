# frozen_string_literal: true
# Fixture for create_file preflights: other-user and limited-access (wave 12).
require "json"
root = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
admin, admin_p = mk("CF Admin")
root.account_users.create!(user: admin)
student, student_p = mk("CF Student")
teacher, teacher_p = mk("CF Teacher")
open_course = Course.create!(name: "CF Open", account: root)
open_course.offer!
sub = root.sub_accounts.create!(name: "CF Limited")
sub.settings[:enable_limited_access_for_students] = true
sub.save!
root.enable_feature!(:allow_limited_access_for_students)
lim_course = Course.create!(name: "CF Limited Course", account: sub)
lim_course.offer!
[open_course, lim_course].each do |c|
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_teacher(teacher, enrollment_state: "active")
end
puts({ admin_p: admin_p.id, student_p: student_p.id, teacher_p: teacher_p.id, student: student.id, teacher: teacher.id,
       open: open_course.id, lim: lim_course.id }.to_json)
