# frozen_string_literal: true
# Fixtures for the classic teacher #show page of a user who can also submit:
# a teacher who is a student too, and an account admin enrolled as a student.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "tcs_#{key}_#{tag}@example.com", account:)
  u
end
both = mk(account, "TCS Both", "b", tag)
admin = mk(account, "TCS Admin", "a", tag)
account.account_users.create!(user: admin)
course = account.courses.create!(name: "TCS Course", workflow_state: "available")
course.disable_feature!(:assignments_2_student)
course.enroll_teacher(both, enrollment_state: "active")
course.enroll_student(both, enrollment_state: "active", allow_multiple_enrollments: true)
course.enroll_student(admin, enrollment_state: "active")
upload = course.assignments.create!(title: "Upload", points_possible: 5, submission_types: "online_upload",
                                    allowed_extensions: %w[pdf docx], workflow_state: "published")
gc = course.group_categories.create!(name: "TCS Groups")
group = gc.groups.create!(name: "G1", context: course)
group.add_user(both)
grouped = course.assignments.create!(title: "Grouped", points_possible: 5, submission_types: "online_text_entry,online_url,online_upload",
                                     group_category: gc, workflow_state: "published")
text = course.assignments.create!(title: "Text", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
puts "TCS_FIXTURES=" + JSON.generate(both: both.pseudonym.id, admin: admin.pseudonym.id, course: course.id,
                                     upload: upload.id, grouped: grouped.id, text: text.id)
