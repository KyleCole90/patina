# frozen_string_literal: true

# Twin fixtures: calendar2_month_spec "deletes a discussion checkpoint and all
# checkpoints and overrides", plus a plain assignment's web destroy.
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
tag = "w16ds_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "DS", course_code: "DS", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  plain = course.assignments.create!(title: "plain", points_possible: 5, due_at: Time.zone.parse("2031-01-01 12:00"))
  topic = DiscussionTopic.create_graded_topic!(course:, title: "graded discussion with checkpoints")
  [[CheckpointLabels::REPLY_TO_TOPIC, "2031-1-1", "2031-1-3"], [CheckpointLabels::REPLY_TO_ENTRY, "2031-1-5", "2031-1-6"]].each do |label, d1, d2|
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: topic, checkpoint_label: label, points_possible: 5, replies_required: (label == CheckpointLabels::REPLY_TO_ENTRY) ? 1 : nil,
      dates: [{ type: "everyone", due_at: Time.zone.parse(d1) },
              { type: "override", set_type: "ADHOC", student_ids: [student.id], due_at: Time.zone.parse(d2) }]
    )
  end
  { "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id, "student_id" => student.id,
    "course_id" => course.id, "ag_id" => plain.assignment_group_id, "plain_id" => plain.id, "cp_id" => topic.assignment_id, "topic_id" => topic.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
