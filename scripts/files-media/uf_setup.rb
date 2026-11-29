# frozen_string_literal: true
# Fixture for the user files page (GET /files, /files/folder/*, /files/search) parity (wave 13).
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "UF Course", account:)
course.offer!
one, one_p = mk("UF One Course")
course.enroll_student(one, enrollment_state: "active")
teacher, teacher_p = mk("UF Teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
none, none_p = mk("UF No Courses")
pages = [
  ["student one course", "/files", "one", 200],
  ["teacher one course", "/files", "teacher", 200],
  ["no courses", "/files", "none", 200],
  ["anon", "/files", nil, 302],
  ["folder student", "/files/folder/courses_#{course.id}", "one", 200],
  ["folder teacher nested", "/files/folder/courses_#{course.id}/sub%20dir", "teacher", 200],
  ["folder bare", "/files/folder", "one", 200],
  ["folder user", "/files/folder/users_#{one.id}", "one", 200],
  ["search", "/files/search?search_term=abc", "none", 200],
  ["folder anon", "/files/folder/courses_#{course.id}", nil, 302],
]
puts({ one_p: one_p.id, teacher_p: teacher_p.id, none_p: none_p.id, pages: }.to_json)
