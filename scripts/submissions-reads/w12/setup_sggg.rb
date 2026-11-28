# Seeds canvas_test_$SLOT: group-graded assignments for speed_grader.json
# (representatives, group comments, ungrouped students). Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, sortable_name: name.split.reverse.join(", "), workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
studs = %w[Ann Bob Cat Dan Eve Fay].map { |n| mk(root, "#{n} Student", tag).first }
course = root.courses.create!(name: "REP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
studs.each { |s| course.enroll_student(s, enrollment_state: "active") }
course.enrollments.find_by(user: studs[5]).deactivate
cat = course.group_categories.create!(name: "Cat #{tag}")
g1 = cat.groups.create!(name: "Zebras", context: course)
g2 = cat.groups.create!(name: "Ants", context: course)
g3 = cat.groups.create!(name: "Gone", context: course)
g1.add_user(studs[0]); g1.add_user(studs[1])
g2.add_user(studs[2]); g2.add_user(studs[3]); g2.add_user(studs[5])
g3.add_user(studs[4]); g3.destroy
a = course.assignments.create!(title: "Group", group_category: cat, points_possible: 10,
                               submission_types: "online_text_entry", turnitin_enabled: true)
a.submit_homework(studs[1], submission_type: "online_text_entry", body: "b")
a.grade_student(studs[0], excuse: true, grader: teacher)
s = a.submissions.find_by(user: studs[3])
s.update_column(:turnitin_data, { "submission_#{s.id}" => { status: "pending" } })
a.submit_homework(studs[2], submission_type: "online_text_entry", body: "c")
a.grade_student(studs[2], grade: 7, grader: teacher)
ind = course.assignments.create!(title: "Individually", group_category: cat, grade_group_students_individually: true,
                                 points_possible: 5, submission_types: "online_text_entry")
plain = course.assignments.create!(title: "No groups", points_possible: 5, submission_types: "online_text_entry")
a.update_submission(studs[1], comment: "group note", group_comment: true, author: teacher)
a.update_submission(studs[1], comment: "just bob", author: teacher)
cat2 = course.group_categories.create!(name: "Empty #{tag}")
none = course.assignments.create!(title: "No groups yet", group_category: cat2, points_possible: 5,
                                  submission_types: "online_text_entry")
# users inserted without a sortable_name (create_users_in_course does this)
User.where(id: [studs[3].id, studs[4].id, studs[1].id]).update_all(sortable_name: nil)
User.where(id: studs[1].id).update_all(name: "Bob van Student Jr.")
puts({ course: course.id, a: a.id, ind: ind.id, none: none.id, s1: studs[1].id, teacher: tt }.to_json)
