%w[plain rubric automatic].each do |key|
  a = course.assignments.create!(title: key, points_possible: 5, submission_types: "online_text_entry", peer_reviews: true, workflow_state: "published", peer_review_count: 1)
  rubric_for(course, "Peer criteria", 5).associate_with(a, course, purpose: "grading", use_for_grading: true) if key == "rubric"
  a.submit_homework(users["stu"], body: "mine")
  a.submit_homework(users["stu2"], body: "theirs")
  # One remaining pairing keeps the randomized candidate order immaterial.
  a.assign_peer_review(users["stu2"], users["stu"])
  a.update_columns(automatic_peer_reviews: true, peer_reviews_due_at: Time.utc(2026, 5, 15)) if key == "automatic"
  out[key] = a.id
end
digest = users["stu"].communication_channels.create!(path: "digest@example.com", path_type: "email")
digest.confirm!
["Peer Review Invitation", "Rubric Assessment Submission Reminder"].each do |name|
  note = Notification.create!(name:, category: "Grading", delay_for: 0)
  channel = users["stu"].communication_channels.first
  channel.confirm! unless channel.active?
  NotificationPolicy.find_or_initialize_by(communication_channel: channel, notification: note).update!(frequency: "immediately")
  NotificationPolicy.find_or_initialize_by(communication_channel: digest, notification: note).update!(frequency: "daily")
end
puts out.to_json
