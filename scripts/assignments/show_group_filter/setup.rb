# frozen_string_literal: true
# Fixtures for assignments#show with filter_speed_grader_by_student_group.
require "json"

account = Account.default
account.enable_feature!(:filter_speed_grader_by_student_group)
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sgf_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SGF Course", workflow_state: "available")
course.update!(filter_speed_grader_by_student_group: true)
teacher = mk(account, "SGF Teacher", "t", tag)
teacher2 = mk(account, "SGF Teacher Two", "t2", tag)
student = mk(account, "SGF Student", "s", tag)
[teacher, teacher2].each { |t| course.enroll_teacher(t, enrollment_state: "active") }
course.enroll_student(student, enrollment_state: "active")
cat = course.group_categories.create!(name: "Project Groups")
g_b = cat.groups.create!(name: "Beta", context: course)
cat.groups.create!(name: "alpha", context: course)
g_b.add_user(student)
teacher.set_preference(:gradebook_settings, course.global_id, { "filter_rows_by" => { "student_group_id" => g_b.id.to_s } })
plain = course.assignments.create!(title: "Plain", points_possible: 5, workflow_state: "published")
grouped = course.assignments.create!(title: "Grouped Individually", points_possible: 5, group_category: cat,
                                     grade_group_students_individually: true, workflow_state: "published")
puts "SGF_FIXTURES=" + JSON.generate(course: course.id, plain: plain.id, grouped: grouped.id,
                                     teacher: teacher.pseudonym.id, teacher2: teacher2.pseudonym.id, student: student.pseudonym.id)
