# Seeds canvas_test_$SLOT: a course with restrict_quantitative_data on,
# graded points/percent/pass_fail assignments, for submissions#show.
# Prints one JSON line.
require "json"
root = Account.default
root.enable_feature!(:restrict_quantitative_data)
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
admin, ta = mk(root, "Ada Admin", tag)
root.account_users.create!(user: admin)
s1, t1 = mk(root, "Stu One", tag)
course = root.courses.create!(name: "RQD #{tag}", workflow_state: "available")
course.restrict_quantitative_data = true
course.save!
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
ids = {}
[["points", 10, "7"], ["percent", 10, "85%"], ["pass_fail", 10, "complete"], ["letter_grade", 20, "B"]].each do |gt, pp, g|
  a = course.assignments.create!(title: gt, grading_type: gt, points_possible: pp, submission_types: "online_text_entry")
  a.submit_homework(s1, submission_type: "online_text_entry", body: "x")
  a.grade_student(s1, grade: g, grader: teacher)
  ids[gt] = a.id
end
ungraded = course.assignments.create!(title: "ungraded", points_possible: 5, submission_types: "online_text_entry")
ungraded.submit_homework(s1, submission_type: "online_text_entry", body: "y")
ids["ungraded"] = ungraded.id
puts({ course: course.id, s1: s1.id, teacher: tt, admin: ta, t1:, asgs: ids }.to_json)
