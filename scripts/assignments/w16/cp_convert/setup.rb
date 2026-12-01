# frozen_string_literal: true
# Twin fixtures: checkpointed topics for PUT date_details (w16 checkpoints).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
tag = "w16cp_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, = mk.call("s2")
  course = root.courses.create!(name: "CP", course_code: "CP", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  sec = course.course_sections.create!(name: "Sec2")
  gc = course.group_categories.create!(name: "GC")
  gr = course.groups.create!(name: "Team A", group_category: gc)
  gr.add_user(s2, "accepted")
  tc = course.group_categories.create!(name: "Tags", non_collaborative: true)
  dtag = course.groups.create!(name: "Tag1", group_category: tc, non_collaborative: true)
  dtag.add_user(s1, "accepted")
  t0 = Time.zone.parse("2031-03-10 15:00:00")
  # like discussion_topic_show_spec: everyone + student + section + group
  asg = course.assignments.create!(name: "CT1", submission_types: ["online_text_entry"])
  ct1 = course.discussion_topics.create!(title: "CT1", discussion_type: "threaded", user: teacher, assignment: asg)
  ct1.update!(group_category: gc)
  [CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each do |label|
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: ct1, checkpoint_label: label,
      dates: [{ type: "everyone", due_at: t0 },
              { type: "override", set_type: "ADHOC", student_ids: [s1.id], due_at: t0 + 1.day, lock_at: t0 + 8.days, unlock_at: t0 - 2.days },
              { type: "override", set_type: "CourseSection", set_id: sec.id, due_at: t0 + 3.days },
              { type: "override", set_type: "Group", set_id: gr.id, due_at: t0 + 2.days }],
      points_possible: (label == CheckpointLabels::REPLY_TO_TOPIC) ? 6 : 7,
      replies_required: (label == CheckpointLabels::REPLY_TO_ENTRY) ? 2 : nil
    )
  end
  pov = ct1.assignment.reload.assignment_overrides.active.index_by(&:set_type)
  # like the module spec: bare checkpoints
  ct2 = DiscussionTopic.create_graded_topic!(course:, title: "CT2")
  [CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each do |label|
    Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct2, checkpoint_label: label, dates: {}, points_possible: 10)
  end
  ct3 = DiscussionTopic.create_graded_topic!(course:, title: "CT3")
  [CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each do |label|
    Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct3, checkpoint_label: label, dates: [{ type: "everyone", due_at: t0 }], points_possible: 4, replies_required: 1)
  end
  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "sec_id" => sec.id, "gc_id" => gc.id, "gr_id" => gr.id, "tc_id" => tc.id, "dtag_id" => dtag.id,
    "ct1_id" => ct1.id, "ct2_id" => ct2.id, "ct3_id" => ct3.id,
    "ov_adhoc" => pov["ADHOC"].id, "ov_sec" => pov["CourseSection"].id, "ov_grp" => pov["Group"].id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
