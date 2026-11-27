# Seeds canvas_test_$SLOT for submissions/previews#show
# (originality_score, historical version, flash notice).
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, p.id]
end

teacher, pt = mk(root, "Tina Teacher", tag)
s1, p1 = mk(root, "Sam Student", tag)
s2, p2 = mk(root, "Sue Student", tag)

course = root.courses.create!(name: "PrevExt #{tag}", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec 1")
sec2 = course.course_sections.create!(name: "Sec 2")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active", section: sec2)

# 1. Originality report on online_text_entry
asg_orig = course.assignments.create!(
  title: "OrigText #{tag}", points_possible: 10, submission_types: "online_text_entry",
  workflow_state: "published",
  turnitin_settings: { originality_report_visibility: "immediate" }
)
sub_orig = asg_orig.submit_homework(s1, submission_type: "online_text_entry", body: "<p>Originality essay</p>")
OriginalityReport.create!(
  submission: sub_orig,
  originality_score: 18.5,
  workflow_state: "scored",
  originality_report_url: "https://plag.example.com/report/1",
  submission_time: sub_orig.submitted_at
)

# 2. Historical versions (2 attempts)
asg_hist = course.assignments.create!(
  title: "HistVer #{tag}", points_possible: 10, submission_types: "online_text_entry",
  workflow_state: "published"
)
sub_hist = asg_hist.submit_homework(s1, submission_type: "online_text_entry", body: "<p>First attempt body</p>", submitted_at: 2.hours.ago)
asg_hist.submit_homework(s1, submission_type: "online_text_entry", body: "<p>Second attempt body</p>", submitted_at: 1.hour.ago)

# 3. Differentiated assignment (only_visible_to_overrides for sec2 -> not visible to s1 -> flash notice)
asg_flash = course.assignments.create!(
  title: "FlashNotice #{tag}", points_possible: 10, submission_types: "online_text_entry",
  workflow_state: "published", only_visible_to_overrides: true
)
asg_flash.assignment_overrides.create!(set: sec2, title: sec2.name)
sub_flash = asg_flash.submissions.create!(
  user: s1, course:, submission_type: "online_text_entry", body: "<p>Earlier work</p>",
  workflow_state: "submitted", submitted_at: 1.hour.ago
)

puts({
  course: course.id,
  teacher: { id: teacher.id, p: pt },
  s1: { id: s1.id, p: p1 },
  s2: { id: s2.id, p: p2 },
  asg_orig: asg_orig.id,
  asg_hist: asg_hist.id,
  asg_flash: asg_flash.id
}.to_json)
