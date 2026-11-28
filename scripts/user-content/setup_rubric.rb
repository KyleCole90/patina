# frozen_string_literal: true

# Fixtures for the rubric long_description diff: an outcome-aligned rubric
# whose outcome description is HTML (rubric criteria get Sanitize.clean).
require "json"

Rails.cache.clear
root = Account.default
ts = Time.now.to_i
teacher = User.create!(name: "RT")
tp = teacher.pseudonyms.create!(unique_id: "rt-#{ts}@example.com", account: root)
student = User.create!(name: "RS")
sp = student.pseudonyms.create!(unique_id: "rs-#{ts}@example.com", account: root)
course = root.courses.create!(name: "R", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
outcome = course.created_learning_outcomes.create!(title: "O", description: "<p>Outcome <b>bold</b> &amp; <a href='/x'>link</a></p><ul><li>one</li></ul><script>x</script>")
course.root_outcome_group.add_outcome(outcome)
rubric = Rubric.new(context: course, title: "R", user: teacher)
rubric.data = [
  { points: 3, description: "Outcome row", long_description: outcome.description, id: 1,
    ratings: [{ points: 3, description: "Rock", criterion_id: 1, id: 2 }, { points: 0, description: "Lame", criterion_id: 1, id: 3 }],
    learning_outcome_id: outcome.id, ignore_for_scoring: "1" },
  { points: 5, description: "Plain", long_description: "<b>raw</b> &amp; kept", id: 4,
    ratings: [{ points: 5, description: "Full", criterion_id: 4, id: 5 }, { points: 0, description: "None", criterion_id: 4, id: 6 }] },
]
rubric.points_possible = 5
rubric.save!
asg = course.assignments.create!(title: "A", points_possible: 8, workflow_state: "published")
rubric.associate_with(asg, course, purpose: "grading")
puts JSON.generate(course_id: course.id, assignment_id: asg.id, rubric_id: rubric.id, users: { teacher: tp.id, student: sp.id })
