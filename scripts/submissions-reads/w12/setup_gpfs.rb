# Seeds canvas_test_$SLOT: a course with grading periods for
# students/submissions?grading_period_id=. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Stu One", tag)
s2, = mk(root, "Stu Two", tag)
course = root.courses.create!(name: "GPFS #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
group = root.grading_period_groups.create!(title: "GP #{tag}")
group.enrollment_terms << course.enrollment_term
p1 = group.grading_periods.create!(title: "One", start_date: 3.months.ago, end_date: 1.month.ago)
p2 = group.grading_periods.create!(title: "Two", start_date: 1.month.ago, end_date: 2.months.from_now)
gone = group.grading_periods.create!(title: "Gone", start_date: 2.years.ago, end_date: 1.year.ago)
gone.destroy
a1 = course.assignments.create!(title: "old", due_at: 6.weeks.ago, points_possible: 5, submission_types: "online_text_entry")
a2 = course.assignments.create!(title: "new", due_at: 1.week.from_now, points_possible: 5, submission_types: "online_text_entry")
a3 = course.assignments.create!(title: "undated", points_possible: 5, submission_types: "online_text_entry")
[a1, a2].each { |a| a.submit_homework(s1, submission_type: "online_text_entry", body: "x") }
other = root.courses.create!(name: "No GP #{tag}", workflow_state: "available")
other.enroll_teacher(teacher, enrollment_state: "active")
other.enroll_student(s1, enrollment_state: "active")
other.assignments.create!(title: "x", points_possible: 1)
puts({ course: course.id, other: other.id, p1: p1.id, p2: p2.id, gone: gone.id, a1: a1.id, a2: a2.id, a3: a3.id,
       s1: s1.id, s2: s2.id, teacher: tt, t1: }.to_json)
