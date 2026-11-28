# frozen_string_literal: true

require "json"

root = Account.default
course = Course.create!(account: root, name: "UpdateSubGate1", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec1")
sec2 = course.course_sections.create!(name: "Sec2")

teacher = User.create!(name: "Teacher")
teacher.pseudonyms.create!(account: root, unique_id: "us_teacher_#{course.id}@example.com", password: "password", password_confirmation: "password")
course.enroll_teacher(teacher, enrollment_state: "active", section: sec1)

limited_ta = User.create!(name: "LimitedTA")
limited_ta.pseudonyms.create!(account: root, unique_id: "us_lta_#{course.id}@example.com", password: "password", password_confirmation: "password")
enr_ta = course.enroll_ta(limited_ta, enrollment_state: "active", section: sec1)
enr_ta.update!(limit_privileges_to_course_section: true)

mk_student = lambda do |tag, sec|
  u = User.create!(name: "Student #{tag}")
  u.pseudonyms.create!(account: root, unique_id: "us_#{tag}_#{course.id}@example.com", password: "password", password_confirmation: "password")
  course.enroll_student(u, enrollment_state: "active", section: sec)
  u
end

s1_rails = mk_student.call("s1r", sec1)
s1_rust  = mk_student.call("s1u", sec1)
s2_rails = mk_student.call("s2r", sec2)
s2_rust  = mk_student.call("s2u", sec2)

outsider = User.create!(name: "Outsider")
outsider.pseudonyms.create!(account: root, unique_id: "us_out_#{course.id}@example.com", password: "password", password_confirmation: "password")

asg_pts = course.assignments.create!(
  title: "Points Asg",
  points_possible: 20,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg_pct = course.assignments.create!(
  title: "Percent Asg",
  points_possible: 100,
  grading_type: "percent",
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg_pf = course.assignments.create!(
  title: "PassFail Asg",
  points_possible: 10,
  grading_type: "pass_fail",
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg_past = course.assignments.create!(
  title: "Past Due Asg",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  due_at: 2.days.ago,
  workflow_state: "published"
)

Account.site_admin.enable_feature! :discussion_checkpoints
cp_topic = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed")
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: cp_topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6
)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: cp_topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 2
)

t0 = 1.hour.ago
sub_r = asg_pts.submission_for_student(s1_rails)
sub_r.update!(submission_type: "online_text_entry", body: "hello world submission", submitted_at: t0, workflow_state: "submitted")
sub_u = asg_pts.submission_for_student(s1_rust)
sub_u.update!(submission_type: "online_text_entry", body: "hello world submission", submitted_at: t0, workflow_state: "submitted")

puts JSON.generate(
  root_id: root.id,
  course_id: course.id,
  teacher_p: teacher.pseudonyms.first.id,
  limited_ta_p: limited_ta.pseudonyms.first.id,
  s1_rails_id: s1_rails.id,
  s1_rust_id: s1_rust.id,
  s2_rails_id: s2_rails.id,
  s2_rust_id: s2_rust.id,
  s1_p: s1_rails.pseudonyms.first.id,
  outsider_p: outsider.pseudonyms.first.id,
  asg_pts_id: asg_pts.id,
  asg_pct_id: asg_pct.id,
  asg_pf_id: asg_pf.id,
  asg_past_id: asg_past.id,
  asg_cp_id: cp_topic.assignment.id,
  s1_rails_anon: sub_r.anonymous_id,
  s1_rust_anon: sub_u.anonymous_id
)
