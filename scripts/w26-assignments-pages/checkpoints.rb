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
puts out.to_json
