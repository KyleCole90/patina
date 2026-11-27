# Seeds canvas_test_$SLOT: legacy turnitin_data on speed_grader.json
# submissions (versioned saves, column-only updates, no versions, anonymous
# grading). Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
studs = (1..4).map { |i| mk(root, "Stu #{i}", tag).first }
course = root.courses.create!(name: "SGT #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
studs.each { |s| course.enroll_student(s, enrollment_state: "active") }
out = { course: course.id, teacher: tt, s1: studs[0].id }
[false, true].each do |anon|
  a = course.assignments.create!(name: "T #{anon}", points_possible: 10, submission_types: "online_text_entry",
                                 turnitin_enabled: true, anonymous_grading: anon)
  sub = a.submit_homework(studs[0], submission_type: "online_text_entry", body: "one")
  sub = a.submit_homework(studs[0], submission_type: "online_text_entry", body: "two")
  sub.turnitin_data ||= {}
  sub.turnitin_data[sub.asset_string] = { similarity_score: 96, state: "failure", status: "scored" }
  sub.turnitin_data[:last_processed_attempt] = 2
  sub.turnitin_data_changed!
  sub.save!
  s2 = a.submit_homework(studs[1], submission_type: "online_text_entry", body: "x")
  s2.update_column(:turnitin_data, { s2.asset_string => { status: "pending" }, "provider" => "turnitin" })
  s3 = a.submissions.find_by(user: studs[2]) # unsubmitted, no versions
  s3.versions.delete_all
  s3.update_column(:turnitin_data, { :"attachment_9" => { status: "error", view_report_url: "/x" }, "status" => "error" })
  a.grade_student(studs[3], grade: 5, grader: teacher)
  out[anon ? :anon : :plain] = a.id
end
puts out.to_json
