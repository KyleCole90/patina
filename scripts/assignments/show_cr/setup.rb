# frozen_string_literal: true
# Fixtures for assignments#show CONDITIONAL_RELEASE_ENV (assignment + rule).
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "scr_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SCR Course", workflow_state: "available", conditional_release: true)
teacher = mk(account, "SCR Teacher", "t", tag)
student = mk(account, "SCR Student", "s", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
trigger = course.assignments.create!(title: "Trigger", description: "<p>desc</p>", points_possible: 100,
                                     submission_types: "online_text_entry", workflow_state: "published")
mp = course.assignments.create!(title: "MP", points_possible: 10, workflow_state: "published")
plain = course.assignments.create!(title: "Plain", points_possible: 5, grading_type: "percent", workflow_state: "published")
later = course.assignments.create!(title: "Later", points_possible: 5, unlock_at: 2.days.from_now, workflow_state: "published")
course.conditional_release_rules.create!(
  trigger_assignment: trigger,
  scoring_ranges: [ConditionalRelease::ScoringRange.new(lower_bound: 0.7, upper_bound: 1.0, assignment_sets: [
    ConditionalRelease::AssignmentSet.new(assignment_set_associations: [ConditionalRelease::AssignmentSetAssociation.new(assignment_id: mp.id)])
  ])]
)
puts "SCR_FIXTURES=" + JSON.generate(course: course.id, trigger: trigger.id, mp: mp.id, plain: plain.id, later: later.id,
                                     teacher: teacher.pseudonym.id, student: student.pseudonym.id)
