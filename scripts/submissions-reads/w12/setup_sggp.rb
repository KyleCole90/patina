# Seeds canvas_test_$SLOT: speed_grader with grading periods (one closed),
# and proxy submissions. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
obs, = mk(root, "Otto Proxy", tag)
studs = (1..3).map { |i| mk(root, "Stu #{i}", tag).first }
course = root.courses.create!(name: "SGGP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
studs.each { |s| course.enroll_student(s, enrollment_state: "active") }
group = root.grading_period_groups.create!(title: "GP #{tag}")
group.enrollment_terms << course.enrollment_term
group.grading_periods.create!(title: "Closed", start_date: 3.months.ago, end_date: 1.month.ago, close_date: 2.weeks.ago)
group.grading_periods.create!(title: "Open", start_date: 1.month.ago, end_date: 2.months.from_now)
a1 = course.assignments.create!(title: "closed gp", due_at: 6.weeks.ago, points_possible: 10, submission_types: "online_text_entry")
a2 = course.assignments.create!(title: "open gp", due_at: 1.week.from_now, points_possible: 10, submission_types: "online_text_entry")
[a1, a2].each { |a| a.submit_homework(studs[0], submission_type: "online_text_entry", body: "x") }
a2.grade_student(studs[1], grade: 7, grader: teacher)
# proxy submission (Submission#proxy_submitter)
course.root_account.enable_feature!(:proxy_file_uploads) rescue nil
a3 = course.assignments.create!(title: "proxy", points_possible: 5, submission_types: "online_text_entry")
s = a3.submit_homework(studs[2], submission_type: "online_text_entry", body: "by proxy")
s.update_columns(proxy_submitter_id: obs.id)
s2 = a3.submit_homework(studs[0], submission_type: "online_text_entry", body: "v1")
s2.update!(proxy_submitter_id: obs.id)
a3.submit_homework(studs[0], submission_type: "online_text_entry", body: "v2")
puts({ course: course.id, a1: a1.id, a2: a2.id, a3: a3.id, s1: studs[0].id, teacher: tt }.to_json)
