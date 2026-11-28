# Seeds canvas_test_$SLOT: originality reports on speed_grader.json
# submissions (pending, scored, error, attachment, resubmission, anonymous,
# mixed with legacy turnitin_data). Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
studs = (1..4).map { |i| mk(root, "Stu #{i}", tag).first }
course = root.courses.create!(name: "SGOR #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
studs.each { |s| course.enroll_student(s, enrollment_state: "active") }
out = { course: course.id, teacher: tt, s1: studs[0].id }
[false, true].each do |anon|
  a = course.assignments.create!(name: "OR #{anon}", points_possible: 10, anonymous_grading: anon,
                                 submission_types: "online_text_entry,online_upload")
  s = a.submit_homework(studs[0], submission_type: "online_text_entry", body: "one")
  s.originality_reports.create!(workflow_state: "pending")
  s = a.submit_homework(studs[0], submission_type: "online_text_entry", body: "two")
  s.originality_reports.create!(originality_score: 96)
  s2 = a.submit_homework(studs[1], submission_type: "online_text_entry", body: "x")
  s2.originality_reports.create!(workflow_state: "error", error_message: "nope")
  s2.update_attribute :turnitin_data, { s2.asset_string => { status: "pending" }, "attachment_7" => { status: "scored" } }
  att = Attachment.create!(context: studs[2], uploaded_data: StringIO.new("hi"), filename: "a.txt")
  s3 = a.submit_homework(studs[2], submission_type: "online_upload", attachments: [att])
  s3.originality_reports.create!(attachment: att, originality_score: 12.345, originality_report_url: "http://example.com/r")
  out[anon ? :anon : :plain] = a.id
end
puts out.to_json
