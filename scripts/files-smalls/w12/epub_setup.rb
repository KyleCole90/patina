# frozen_string_literal: true
# Fixture for epub_exports#index HTML parity (wave 12).
require "json"
account = Account.default
account.enable_feature!(:epub_export)
course = Course.create!(name: "Epub Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("EP Teacher")
student, student_p = mk("EP Student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
puts({ teacher_p: teacher_p.id, student_p: student_p.id,
       pages: [["epub teacher", "/epub_exports", "teacher", 200], ["epub student", "/epub_exports", "student", 200],
               ["epub anon", "/epub_exports", nil, 302]] }.to_json)
