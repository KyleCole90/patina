# frozen_string_literal: true
# Twin fixtures: date_details narrow fallbacks (item 3):
#   - checkpointed parent changing only_visible_to_overrides (false->true and true->false)
#   - Course override with missing date keys (and everyone with missing date keys)
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
tag = "w16at2_lod_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, = mk.call("s2")
  course = root.courses.create!(name: "LODEDGE", course_code: "LODEDGE", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")

  t0 = Time.zone.parse("2031-03-10 15:00:00")
  dt1 = DiscussionTopic.create_graded_topic!(course:, title: "LOD1")
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt1, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
    dates: [{ type: "everyone", due_at: t0, unlock_at: t0 - 2.days, lock_at: t0 + 5.days }], points_possible: 5
  )
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt1, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
    dates: [{ type: "everyone", due_at: t0 + 1.day, unlock_at: t0 - 2.days, lock_at: t0 + 5.days }], points_possible: 5, replies_required: 2
  )

  dt2 = DiscussionTopic.create_graded_topic!(course:, title: "LOD2")
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt2, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
    dates: [{ type: "everyone", due_at: t0, unlock_at: t0 - 1.day, lock_at: t0 + 6.days }], points_possible: 4
  )
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt2, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
    dates: [{ type: "everyone", due_at: t0 + 1.day, unlock_at: t0 - 1.day, lock_at: t0 + 6.days }], points_possible: 6, replies_required: 1
  )

  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "dt1_id" => dt1.id, "dt2_id" => dt2.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
