# frozen_string_literal: true
# Fixture for the accessibility page's unauthorized render (wave 14).
require "json"
account = Account.default
account.enable_feature!(:a11y_checker_ga1)
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "A11y <Course>", account:)
course.offer!
pubc = Course.create!(name: "Public A11y", account:, is_public: true)
pubc.offer!
unpub = Course.create!(name: "Unpub A11y", account:)
teacher, teacher_p = mk("A11y Teacher")
student, student_p = mk("A11y Student")
other, other_p = mk("A11y Other")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
pubc.enroll_student(student, enrollment_state: "active")
unpub.enroll_student(student, enrollment_state: "active")
pages = [
  ["teacher ok", "/courses/#{course.id}/accessibility", "teacher", 200],
  ["student refused", "/courses/#{course.id}/accessibility", "student", 401],
  ["student embedded", "/courses/#{course.id}/accessibility?embedded=1", "student", 401],
  ["student public course", "/courses/#{pubc.id}/accessibility", "student", 401],
  ["student unpublished course", "/courses/#{unpub.id}/accessibility", "student", 401],
  ["other refused", "/courses/#{course.id}/accessibility", "other", 401],
  ["anon", "/courses/#{course.id}/accessibility", nil, 302],
]
puts({ teacher_p: teacher_p.id, student_p: student_p.id, other_p: other_p.id, pages: }.to_json)
