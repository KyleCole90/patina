# Seeds canvas_test_$SLOT for discussion_entries in submission JSON.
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
_out, tout = mk(root, "Otto Outsider", tag)
course = root.courses.create!(name: "DE #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

cp = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed")
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6
)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 1
)
plain = DiscussionTopic.create_graded_topic!(course:, title: "graded plain")

html = "<p>first post from sam</p>"
[cp, plain].each do |t|
  e1 = t.reply_from(user: s1, html:)
  t.reply_from(user: s2, text: "second")
  e1.reply_from(user: s2, text: "reply to sam")
  e1.reply_from(user: s1, text: "self reply")
  gone = t.reply_from(user: s1, text: "deleted")
  gone.destroy
end

puts({ course: course.id, cp: cp.assignment_id, plain: plain.assignment_id,
       s1: s1.id, s2: s2.id, teacher: tt, t1:, t2:, out: tout }.to_json)
