# frozen_string_literal: true
# Fixtures for assignments pages that render shared/unauthorized for a logged-in user.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "unp_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "UNP Course", workflow_state: "available")
teacher = mk(account, "UNP Teacher", "t", tag)
student = mk(account, "UNP Student", "s", tag)
outsider = mk(account, "UNP Outsider", "o", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
moderated = course.assignments.create!(title: "Moderated", points_possible: 10, moderated_grading: true, grader_count: 2,
                                       final_grader: teacher, workflow_state: "published")
hidden = course.assignments.create!(title: "Unpublished", points_possible: 5, workflow_state: "unpublished")
pr = course.assignments.create!(title: "PR", points_possible: 5, submission_types: "online_text_entry", peer_reviews: true,
                                workflow_state: "published")
puts "UNP_FIXTURES=" + JSON.generate(course: course.id, moderated: moderated.id, hidden: hidden.id, pr: pr.id,
                                     teacher: teacher.pseudonym.id, student: student.pseudonym.id, outsider: outsider.pseudonym.id)
