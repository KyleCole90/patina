# frozen_string_literal: true
# Fixtures for assignments pages that raise RecordNotFound (missing or deleted rows).
require "json"
account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "w16a404_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk.call("W16A404 Teacher", "t")
student = mk.call("W16A404 Student", "s")
outsider = mk.call("W16A404 Outsider", "o")
course = account.courses.create!(name: "W16A 404", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
gone = course.assignments.create!(title: "Gone", peer_reviews: true, submission_types: "online_text_entry", workflow_state: "published")
gone.destroy
puts "W16A404_FIXTURES=" + JSON.generate(teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                                         outsider: outsider.pseudonym.id, course: course.id, gone: gone.id,
                                         missing: Assignment.maximum(:id) + 1000)
