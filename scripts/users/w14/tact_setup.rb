# frozen_string_literal: true
# Teacher activity report whose student names need query escaping.
require_relative "_reset"
root = Account.default
course = Course.create!(name: "Interaction Course", account: root, workflow_state: "available")
teacher = User.create!(name: "Tea Cher", workflow_state: "registered")
tp = teacher.pseudonyms.create!(account: root, unique_id: "tea@example.com")
course.enroll_teacher(teacher, enrollment_state: "active")
["jake@test.com", "Alpha Student", "O'Brien & Co/x+y=e;", "Zed ~-_.*()%", "Ünïcode Émile", "Item 10", "Item 9", "abe lower", "Abe Upper"].each_with_index do |n, i|
  u = User.create!(name: n, workflow_state: "registered")
  u.pseudonyms.create!(account: root, unique_id: "s#{i}@example.com")
  course.enroll_student(u, enrollment_state: "active")
end
puts({ teacher: tp.id, teacher_user: teacher.id, course: course.id }.to_json)
