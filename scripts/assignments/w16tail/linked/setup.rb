# frozen_string_literal: true

# Twin fixtures: assignment saves that also save the linked quiz or topic
# (`update_submittable`), as the index-page and calendar edit dialogs send them.
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16ls_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  sub = Account.create!(name: "sub #{side}", parent_account: root)
  sub.enable_feature!(:discussion_checkpoints)
  course = sub.courses.create!(name: "LS", course_code: "LS", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.require_assignment_group
  ag = course.assignment_groups.active.first
  quiz_a = course.assignments.create!(name: "Testy!", submission_types: "online_quiz")
  topic_a = course.assignments.create!(name: "Discuss!", points_possible: "5", submission_types: "discussion_topic")
  # like calendar2_common's create_graded_discussion
  cal_a = course.assignments.create!(title: "assignment", points_possible: 10, due_at: Time.zone.parse("2031-03-09 15:00:00"),
                                     submission_types: "online_text_entry", only_visible_to_overrides: true)
  course.discussion_topics.create!(title: "Graded Discussion", assignment: cal_a)
  cp = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed discussion")
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
                                                       dates: [{ type: "everyone", due_at: Time.zone.parse("2031-03-10 15:00:00") }], points_possible: 6)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
                                                       dates: [{ type: "everyone", due_at: Time.zone.parse("2031-03-11 15:00:00") }], points_possible: 7, replies_required: 2)
  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "course_id" => course.id, "ag_id" => ag.id,
    "quiz_a" => quiz_a.id, "quiz_id" => quiz_a.reload.quiz.id, "topic_a" => topic_a.id, "topic_t" => topic_a.reload.discussion_topic.id,
    "cal_a" => cal_a.id, "cal_t" => cal_a.reload.discussion_topic.id, "cp_a" => cp.assignment_id, "cp_t" => cp.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
