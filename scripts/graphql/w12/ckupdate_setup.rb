# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionTopic on checkpointed topics (wave 12).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
tag = "w12ku_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "GC #{side}", course_code: "GC", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "G1")
  out = { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
          "course_id" => course.id, "g1_id" => g1.id }
  a7 = course.assignments.create!(title: "K7", submission_types: "discussion_topic", points_possible: 10, assignment_group: g1, due_at: Time.utc(2027, 2, 1, 12))
  a7.discussion_topic.update!(message: "<p>K7 body</p>", discussion_type: "threaded", user: teacher)
  out["t7_id"] = a7.discussion_topic.id
  [10, 11].each do |i|
    t = course.discussion_topics.create!(title: "K#{i}", message: "<p>K#{i} body</p>", user: teacher, discussion_type: "threaded")
    out["t#{i}_id"] = t.id
  end
  [1, 2, 3, 4, 5, 6, 8, 9, 12].each do |i|
    adhoc = [4, 6, 9].include?(i)
    a = course.assignments.create!(title: "K#{i}", submission_types: "discussion_topic", points_possible: 0, assignment_group: g1, has_sub_assignments: true, only_visible_to_overrides: adhoc)
    t = a.discussion_topic
    t.update!(message: "<p>K#{i} body</p>", discussion_type: "threaded", user: teacher)
    d1 = adhoc ? [{ type: "override", set_type: "ADHOC", student_ids: [s1.id], due_at: Time.utc(2027, 2, 1, 12) }] : [{ type: "everyone", due_at: Time.utc(2027, 2, 1, 12) }]
    d2 = adhoc ? [{ type: "override", set_type: "ADHOC", student_ids: [s1.id], due_at: Time.utc(2027, 2, 8, 12) }] : [{ type: "everyone", due_at: Time.utc(2027, 2, 8, 12) }]
    Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: t, checkpoint_label: "reply_to_topic", points_possible: 5, dates: d1)
    Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: t, checkpoint_label: "reply_to_entry", points_possible: 4, dates: d2, replies_required: 2)
    out["t#{i}_id"] = t.id
    out["a#{i}_id"] = a.id
  end
  out
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
