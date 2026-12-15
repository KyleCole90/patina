root.enable_feature!(:discussion_checkpoints)
course = root.courses.create!(name: "Debate course", workflow_state: "available")
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
out[:course] = course.id
out[:group] = course.assignment_groups.create!(name: "Seminars").id
note = Notification.create!(name: "Checkpoints Created", category: "Due Date", delay_for: 0)
{ "stu" => "immediately", "teach" => "daily" }.each do |key, freq|
  channel = users[key].communication_channels.first
  channel.confirm!
  NotificationPolicy.find_or_initialize_by(communication_channel: channel, notification: note).update!(frequency: freq)
end
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
tags = 2.times.map do |n|
  category = course.group_categories.create!(name: "Tags #{n}", non_collaborative: true)
  tag = course.groups.create!(name: "Tag #{n}", group_category: category, non_collaborative: true)
  tag.add_user(users["stu"], "accepted")
  tag
end
%w[dates missing invalid stale tagged].each do |key|
  topic = DiscussionTopic.create_graded_topic!(course:, title: key)
  out[key] = topic.id
  [CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each_with_index do |label, index|
    next if key == "missing" && index.zero?
    dates = [{ type: "everyone" }]
    if key == "tagged"
      tags.each_with_index do |tag, n|
        dates << { type: "override", set_type: "Group", set_id: tag.id, due_at: Time.utc(2027, 4, n + index + 1) }
      end
    end
    Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: label,
      dates:, points_possible: 5, replies_required: 2, updating_user: users["teach"])
  end
  topic.update_column(:reply_to_entry_required_count, 0) if key == "invalid"
  topic.assignment.update_columns(has_sub_assignments: false, due_at: Time.utc(2027, 3, 1)) if key == "stale"
end
out[:dated] = course.assignments.create!(title: "Essay", workflow_state: "published", submission_types: "online_text_entry").id
changed = Notification.create!(name: "Assignment Due Date Changed", category: "Due Date", delay_for: 0)
NotificationPolicy.find_or_initialize_by(communication_channel: users["stu"].communication_channels.first,
                                         notification: changed).update!(frequency: "immediately")
puts out.to_json
