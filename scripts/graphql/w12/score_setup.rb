# frozen_string_literal: true
# Twin fixtures for UpdateSubmissionScore (wave 12 graphql-writes).
require "json"
tag = "w12ss_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.enable_feature!(:discussion_checkpoints)

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, = mk.call("s2")
  course = root.courses.create!(name: "SS #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  plain = course.assignments.create!(title: "P", points_possible: 10, submission_types: "online_text_entry")
  plain.submit_homework(s1, body: "x")
  ck = course.assignments.create!(title: "CK", submission_types: "discussion_topic", points_possible: 9)
  topic = ck.discussion_topic
  topic.create_checkpoints(reply_to_topic_points: 5, reply_to_entry_points: 4)
  topic.reload
  e = topic.discussion_entries.create!(user: s1, message: "root")
  topic.discussion_entries.create!(user: s2, message: "reply", parent_entry: e)
  rtt = topic.reply_to_topic_checkpoint
  rte = topic.reply_to_entry_checkpoint
  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "plain_id" => plain.id, "ck_id" => ck.id, "rtt_id" => rtt.id, "rte_id" => rte.id,
    "p_s1" => plain.submissions.find_by(user: s1).id, "p_s2" => plain.submissions.find_by(user: s2).id,
    "rtt_s1" => rtt.submissions.find_by(user: s1).id, "rte_s2" => rte.submissions.find_by(user: s2).id,
    "rte_s1" => rte.submissions.find_by(user: s1).id
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
