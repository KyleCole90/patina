# frozen_string_literal: true
# Fixtures for the root account's default assignment tool on #index and #edit.
# Sets the settings on Account.default; teardown.rb restores them.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
u = User.create!(name: "DFT Teacher")
u.pseudonyms.create!(unique_id: "dft_t_#{tag}@example.com", account:)
course = account.courses.create!(name: "DFT Course", workflow_state: "available")
course.enroll_teacher(u, enrollment_state: "active")
asg = course.assignments.create!(title: "DFT", points_possible: 1, workflow_state: "published")
account.settings[:default_assignment_tool_url] = "http://example.com/default_tool"
account.settings[:default_assignment_tool_name] = "Default Tool"
account.settings[:default_assignment_tool_button_text] = "Pick"
account.save!
puts "DFT_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, teacher: u.pseudonym.id)
