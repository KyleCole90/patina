# Seeds canvas_test_$SLOT for gate 1 of submissions-reads (discussion checkpoints
# and discussion_entries in submission_json). Prints one JSON line of ids/tokens.
require "json"

root = Account.default
root.enable_feature!(:discussion_checkpoints)
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
s3, t3 = mk(root, "Sid Three", tag)
course = root.courses.create!(name: "Checkpoints #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }

topic = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed")
rtt = Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 2.days.ago }], points_possible: 3
)
rte = Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 1.day.ago }], points_possible: 9, replies_required: 2
)
root_entry = topic.discussion_entries.create!(user: s1, message: "reply to topic")
2.times { |i| topic.discussion_entries.create!(user: s1, message: "reply #{i}", parent_entry: root_entry) }
gone = topic.discussion_entries.create!(user: s1, message: "deleted")
gone.destroy
rtt.grade_student(s3, grade: 2, grader: teacher)
topic.discussion_entries.create!(user: s3, message: "s3 reply")

plain = course.discussion_topics.create!(title: "plain graded", user: teacher,
  assignment: course.assignments.create!(title: "plain graded", submission_types: "discussion_topic", points_possible: 5))
plain.discussion_entries.create!(user: s2, message: "<p>hi <b>there</b></p>")
e2 = plain.discussion_entries.create!(user: s2, message: "second")
plain.discussion_entries.create!(user: s1, message: "from s1", parent_entry: e2)

puts({ course: course.id, cp: topic.assignment_id, plain: plain.assignment_id,
       s1: s1.id, s2: s2.id, s3: s3.id,
       teacher: tt, t1:, t2:, t3: }.to_json)
