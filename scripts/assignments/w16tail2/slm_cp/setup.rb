# frozen_string_literal: true
# Twin fixtures: GraphQL UpdateDiscussionTopic on checkpointed topics changing overrides (item 1).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
tag = "w16at2_slm_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, = mk.call("s2")
  course = root.courses.create!(name: "SLMCP", course_code: "SLMCP", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  sec1 = course.course_sections.create!(name: "section 1")
  sec2 = course.course_sections.create!(name: "section 2")
  sec3 = course.course_sections.create!(name: "section 3")
  course.enroll_student(s1, enrollment_state: "active", section: sec1, allow_multiple_enrollments: true)
  course.enroll_student(s1, enrollment_state: "active", section: sec2, allow_multiple_enrollments: true)
  course.enroll_student(s1, enrollment_state: "active", section: sec3, allow_multiple_enrollments: true)
  course.enroll_student(s2, enrollment_state: "active", section: sec2)

  t0 = Time.zone.parse("2031-03-10 15:00:00")
  # Topic 1: matches discussions_edit_page_spec.rb:1628 (everyone -> ADHOC override for s1, points 6->5)
  dt1 = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed discussion")
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt1, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
    dates: [{ type: "everyone", due_at: t0 }], points_possible: 6
  )
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt1, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
    dates: [{ type: "everyone", due_at: t0 }], points_possible: 7, replies_required: 5
  )

  # Topic 2: starts only_visible_to_overrides with ADHOC for s1 (s2 has NO sub-assignment submissions),
  # then adds CourseSection override for sec2 so s2 gets parent + checkpoint submissions.
  dt2 = DiscussionTopic.create_graded_topic!(course:, title: "cp topic 2")
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt2, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
    dates: [{ type: "override", set_type: "ADHOC", student_ids: [s1.id], due_at: t0 }], points_possible: 5
  )
  Checkpoints::DiscussionCheckpointCreatorService.call(
    discussion_topic: dt2, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
    dates: [{ type: "override", set_type: "ADHOC", student_ids: [s1.id], due_at: t0 + 1.day }], points_possible: 5, replies_required: 2
  )

  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "ag_id" => dt1.assignment.assignment_group_id,
    "sec1_id" => sec1.id, "sec2_id" => sec2.id, "dt1_id" => dt1.id, "dt2_id" => dt2.id,
    "a1_id" => dt1.assignment_id, "a2_id" => dt2.assignment_id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
