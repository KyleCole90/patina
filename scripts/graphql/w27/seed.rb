# frozen_string_literal: true

# Extend the w26 GraphQL fixture for w22/probe.py.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
course.root_account.enable_feature!(:discussion_checkpoints)
seed["other_group"] = course.assignment_groups.create!(name: "Second group").id
%w[g2 g5].each do |key|
  topic = DiscussionTopic.find(seed.fetch(key))
  %w[reply_to_topic reply_to_entry].each do |label|
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: topic, checkpoint_label: label, dates: [{ type: "everyone", due_at: nil }],
      points_possible: 5, replies_required: 1, updating_user: teacher
    )
  end
  topic.discussion_entries.create!(user: student, message: "Checkpoint reply") if key == "g5"
end
ConditionalRelease::Rule.create!(course:, trigger_assignment: DiscussionTopic.find(seed.fetch("g6")).assignment)
topic = DiscussionTopic.find(seed.fetch("g3"))
topic.discussion_entries.create!(user: student, message: "My contribution")
rubric = Assignment.find(seed.fetch("rv_assignment")).rubric
rubric.associate_with(topic.assignment, course, purpose: "grading", use_for_grading: true)
topic = DiscussionTopic.find(seed.fetch("g4"))
topic.update!(group_category_id: seed.fetch("gcat"))
seed["child"] = topic.child_topics.first.id
File.write(ARGV.fetch(0), JSON.generate(seed))
