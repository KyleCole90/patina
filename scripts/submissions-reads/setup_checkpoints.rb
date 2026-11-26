# Seeds canvas_test_$SLOT for students/submissions on discussion checkpoints.
# Prints one JSON line of ids/tokens.
require "json"

root = Account.default
tag = SecureRandom.hex(4)
Account.site_admin.enable_feature! :discussion_checkpoints

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
s3, = mk(root, "Sid Three", tag)
ta, tta = mk(root, "Tad Assistant", tag)
_out, tout = mk(root, "Otto Outsider", tag)
course = root.courses.create!(name: "CP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
sec2 = course.course_sections.create!(name: "Two")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course.enroll_student(s3, enrollment_state: "active", section: sec2)
course.enroll_ta(ta, enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)

topic = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed discussion")
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6
)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 2
)
plain = course.assignments.create!(name: "Plain", points_possible: 10, submission_types: "online_text_entry")
plain.submit_homework(s2, body: "hi")

# s1 replies to the topic (needs grading); s2 replies and is graded on that checkpoint
e1 = topic.reply_from(user: s1, text: "first")
topic.reply_from(user: s2, text: "second")
e1.reply_from(user: s2, text: "reply to sam")
rtt = topic.assignment.sub_assignments.find_by(sub_assignment_tag: CheckpointLabels::REPLY_TO_TOPIC)
rtt.grade_student(s2, grade: 5, grader: teacher)

puts({ course: course.id, s1: s1.id, s2: s2.id, s3: s3.id,
       teacher: tt, ta: tta, t1:, t2:, out: tout }.to_json)
