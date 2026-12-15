root.enable_feature!(:new_sis_integrations)
root.settings[:sis_syncing] = { value: true }
root.settings[:sis_require_assignment_due_date] = { value: true }
root.save!
term = root.enrollment_terms.create!(name: "Spring")
course = root.courses.create!(name: "Quiz dates", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
out[:course] = course.id
out[:section] = course.default_section.id
group = course.assignment_groups.create!(name: "Tests")
%w[closed open].each do |key|
  q = course.quizzes.create!(title: key, quiz_type: "assignment", assignment_group: group,
                             due_at: Time.utc(2026, key == "closed" ? 2 : 5, 8, 11), workflow_state: "available")
  q.assignment.update_columns(post_to_sis: true, workflow_state: "published")
  out[key] = q.id
end
periods = root.grading_period_groups.create!(title: "Year")
periods.enrollment_terms << term
periods.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 31, 23, 59), close_date: Time.utc(2026, 4, 1))
periods.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 4, 1), end_date: Time.utc(2026, 6, 30, 23, 59), close_date: Time.utc(2026, 7, 1))
note = Notification.create!(name: "Assignment Due Date Changed", category: "Due Date", delay_for: 0)
channel = users["stu"].communication_channels.first
channel.confirm!
NotificationPolicy.find_or_initialize_by(communication_channel: channel, notification: note).update!(frequency: "immediately")
puts out.to_json
