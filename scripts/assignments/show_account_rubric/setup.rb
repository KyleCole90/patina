# frozen_string_literal: true
# Fixtures for assignments#show and #rubric with an account-owned rubric.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sar_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SAR Course", workflow_state: "available")
teacher = mk(account, "SAR Teacher", "t", tag)
student = mk(account, "SAR Student", "s", tag)
admin = mk(account, "SAR Admin", "a", tag)
outsider = mk(account, "SAR Outsider", "o", tag)
account.account_users.create!(user: admin)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_teacher(admin, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "Account Rubric Essay", points_possible: 10, submission_types: "online_text_entry",
                                 workflow_state: "published")
rubric = Rubric.create!(context: account, title: "Account Rubric", points_possible: 10, data: [
  { id: "c1", description: "Clarity", long_description: "Clear", points: 10,
    ratings: [{ id: "r1", description: "Full", long_description: "", points: 10 }, { id: "r2", description: "None", long_description: "", points: 0 }] }
])
RubricAssociation.create!(rubric:, association_object: asg, context: course, use_for_grading: true, purpose: "grading")
puts "SAR_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                                     admin: admin.pseudonym.id, outsider: outsider.pseudonym.id)
