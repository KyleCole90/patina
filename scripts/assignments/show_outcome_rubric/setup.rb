# frozen_string_literal: true
# Fixtures for assignments#show with a rubric whose outcome criterion has an HTML long_description
# (`Sanitize.clean` in shared/_rubric_criterion).
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sor_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SOR Course", workflow_state: "available")
teacher = mk(account, "SOR Teacher", "t", tag)
student = mk(account, "SOR Student", "s", tag)
outsider = mk(account, "SOR Outsider", "o", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "Outcome Rubric Essay", points_possible: 10, submission_types: "online_text_entry",
                                 workflow_state: "published")
outcome = course.created_learning_outcomes.create!(title: "Outcome & More", short_description: "Outcome & More",
                                                    description: "<p>Do <b>this</b> &amp; that <script>alert(1)</script><a href=\"http://x.example\">link</a></p>")
course.root_outcome_group.add_outcome(outcome)
rubric = course.rubrics.create!(title: "Outcome Rubric", points_possible: 10, user: teacher)
rubric.update_criteria(criteria: {
  "0" => { description: "Plain", long_description: "<em>plain</em> & raw", points: 5,
           ratings: { "0" => { description: "Full", points: 5 }, "1" => { description: "None", points: 0 } } },
  "1" => { description: "Outcome & More", learning_outcome_id: outcome.id, points: 5, mastery_points: 3,
           ratings: { "0" => { description: "Exceeds", points: 5 }, "1" => { description: "None", points: 0 } } }
})
rubric.save!
RubricAssociation.create!(rubric:, association_object: asg, context: course, use_for_grading: true, purpose: "grading")
puts "SOR_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                                     admin: teacher.pseudonym.id, outsider: outsider.pseudonym.id,
                                     long: rubric.reload.data.map { |c| c[:long_description] })
