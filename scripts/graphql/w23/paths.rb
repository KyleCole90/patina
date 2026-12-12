# frozen_string_literal: true

# Use a separate copy of the modules.rb fixture.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("modules_course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
mod = course.context_modules.create!(name: "Paths and checkpoints")
assignment = course.assignments.create!(name: "Replies", points_possible: 10)
assignment.publish! unless assignment.published?
topic = course.discussion_topics.create!(title: "Replies", user: teacher, message: "Discuss",
                                         discussion_type: "threaded", assignment:)
topic.create_checkpoints(reply_to_topic_points: 6, reply_to_entry_points: 4)
topic.assignment.reload.sub_assignments.each_with_index { |a, i| a.update!(due_at: Time.utc(2027, 1, i + 1, 9)) }
mod.add_item(type: "discussion_topic", id: topic.id)
trigger = course.assignments.create!(name: "Trigger", points_possible: 10)
target = course.assignments.create!(name: "Follow up", points_possible: 10)
[trigger, target].each { |a| a.publish! unless a.published? }
association = ConditionalRelease::AssignmentSetAssociation.new(assignment_id: target.id)
set = ConditionalRelease::AssignmentSet.new(assignment_set_associations: [association])
range = ConditionalRelease::ScoringRange.new(lower_bound: 0.0, upper_bound: 1.0, assignment_sets: [set])
course.conditional_release_rules.create!(trigger_assignment: trigger, scoring_ranges: [range])
course.update!(conditional_release: true)
mod.add_item(type: "assignment", id: trigger.id)
student = User.find(seed.fetch("student_id"))
parent = topic.assignment.reload
parent.find_or_create_submission(student)
subs = parent.sub_assignments.map { |a| a.find_or_create_submission(student) }
seed.merge!(paths: mod.id, checkpoint_topic: topic.id, parent: parent.id, checkpoint_submission: subs.first.id)
File.write(ARGV.fetch(0), JSON.generate(seed))

# Active notifications and a separate invitation linked through an active email.
[1, 2, 5].each do |period|
  AccountNotification.create!(account: course.account, subject: "Cycle #{period}", user: teacher,
                              message: "Period #{period}", start_at: Time.utc(2026, 1, 1),
                              end_at: Time.utc(2027, 1, period), months_in_display_cycle: period)
end
address = "temporary-#{student.id}@example.com"
student.communication_channels.create!(path: address, path_type: "email", workflow_state: "active")
pending = User.create!(name: "Invited", workflow_state: "creation_pending")
pending.communication_channels.create!(path: address.upcase, path_type: "email", workflow_state: "unconfirmed")
course.enroll_student(pending, enrollment_state: "invited")
