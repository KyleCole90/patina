# frozen_string_literal: true

# Extend the topic fixture in an independent snapshot.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
seed["teacher_id"] = teacher.id
seed["outsider_id"] = Pseudonym.find(seed.fetch("outsider_pid")).user_id
courses = 23.times.map do |i|
  c = Course.create!(name: format("Page %02d", i), account: Account.default, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c
end
seed["book_course"] = courses.first.id
seed["book_users"] = 25.times.map do |i|
  name = format("Recipient %02d", i)
  student = User.create!(name:, sortable_name: name)
  student.pseudonyms.create!(unique_id: "book_#{student.id}", account: Account.default, sis_user_id: "SIS#{student.id}")
  courses.first.enroll_student(student, enrollment_state: "active")
  [student.sortable_name, student.id]
end
File.write(ARGV.fetch(0), JSON.generate(seed))
