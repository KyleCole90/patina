# Seeds canvas_test_$SLOT: moderated assignments whose selected provisional grade has an
# outcome-aligned rubric assessment, one assignment per (case, server).
require "json"
root = Account.default
root.enable_feature!(:moderated_grading)
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, pt = mk(root, "Pp Teacher", tag)
ta, pta = mk(root, "Pp Ta", tag)
student, _ps = mk(root, "Pp Student", tag)
course = root.courses.create!(name: "PP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_ta(ta, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
outcome = course.created_learning_outcomes.create!(title: "new outcome", description: "x", calculation_method: "highest")
course.root_outcome_group.add_outcome(outcome)
def rubric_for(course, outcome, mastery)
  r = course.rubrics.build(title: "My Rubric", context: course)
  r.update_criteria(criteria: {
                      "0" => { points: 3, mastery_points: mastery, description: "Outcome row", learning_outcome_id: outcome.id,
                               ratings: { "0" => { points: 3, description: "Rockin'" }, "1" => { points: 0, description: "Lame" } } },
                      "1" => { points: 5, description: "no outcome row",
                               ratings: { "0" => { points: 5, description: "Amazing" }, "1" => { points: 0, description: "no bueno" } } }
                    })
  r
end
def world(course, name, outcome, teacher, ta, student, opts)
  a = course.assignments.create!(title: name, final_grader: teacher, grader_count: 2, moderated_grading: true,
                                 points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  r = rubric_for(course, outcome, opts[:mastery] || 0)
  assoc = r.associate_with(a, course, purpose: "grading", use_for_grading: true, hide_outcome_results: opts[:hidden] || false)
  assoc.update!(hide_points: true) if opts[:hide_points]
  a.submit_homework(student, submission_type: "online_text_entry", body: "asdf")
  sub = a.submissions.find_by(user: student)
  pg = sub.find_or_create_provisional_grade!(ta, score: 8)
  c0, c1 = r.criteria.map { |c| c[:id] }
  assoc.assess(user: student, assessor: ta, artifact: pg,
               assessment: { assessment_type: "grading", "criterion_#{c0}": { points: opts[:pts] || 3 }, "criterion_#{c1}": { points: 5 } })
  sel = a.moderated_grading_selections.find_or_create_by!(student:)
  sel.update!(provisional_grade: pg)
  { a: a.id, sub: sub.id, assoc: assoc.id }
end
cases = { "plain" => {}, "below mastery" => { mastery: 2, pts: 0 }, "hidden results" => { hidden: true }, "hide points" => { hide_points: true } }
worlds = cases.to_h do |k, o|
  [k, { rails: world(course, "PP #{k} R", outcome, teacher, ta, student, o), rust: world(course, "PP #{k} U", outcome, teacher, ta, student, o) }]
end
def plain(course, name, outcome, student)
  a = course.assignments.create!(title: name, points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  r = rubric_for(course, outcome, 0)
  assoc = r.associate_with(a, course, purpose: "grading", use_for_grading: true)
  a.submit_homework(student, submission_type: "online_text_entry", body: "asdf")
  c0, c1 = r.criteria.map { |c| c[:id] }
  { a: a.id, sub: a.submissions.find_by(user: student).id, assoc: assoc.id, c0:, c1: }
end
puts({ course: course.id, pt:, pta:, student: student.id, worlds:,
       plain: { rails: plain(course, "PP plain R", outcome, student), rust: plain(course, "PP plain U", outcome, student) } }.to_json)
