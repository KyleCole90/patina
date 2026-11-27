# Seeds canvas_test_$SLOT for regrade version-count parity.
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
course = root.courses.create!(name: "VER #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
studs = (1..4).map { |i| s, = mk(root, "Stu #{i}", tag); course.enroll_student(s, enrollment_state: "active"); s }
plain = DiscussionTopic.create_graded_topic!(course:, title: "graded plain")
cp = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed")
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6)
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 1)
text = course.assignments.create!(title: "essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
studs.each do |s|
  plain.reply_from(user: s, text: "hi")
  cp.reply_from(user: s, text: "hi")
  text.submit_homework(s, submission_type: "online_text_entry", body: "essay")
end
puts({ root: root.id, course: course.id, plain: plain.assignment_id, cp: cp.assignment_id, text: text.id,
       studs: studs.map(&:id), teacher: tt, tpseudo: teacher.pseudonyms.first.id }.to_json)
