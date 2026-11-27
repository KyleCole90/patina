# Seeds canvas_test_$SLOT for provisional_grades#publish (score recomputation, comments, rubrics).
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  tok = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token
  [u, p.id, tok]
end

final_grader, _, t_final = mk(root, "Final Grader", tag)
grader2, _, t_g2 = mk(root, "Second Grader", tag)
s1, _, t_s1 = mk(root, "Student One", tag)
s2, _, t_s2 = mk(root, "Student Two", tag)

def make_course(root, tag, suffix, final_grader, grader2, s1, s2)
  course = root.courses.create!(name: "ModPub #{suffix} #{tag}", workflow_state: "available")
  course.enroll_teacher(final_grader, enrollment_state: "active")
  course.enroll_teacher(grader2, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")

  asg = course.assignments.create!(
    title: "ModAsg #{suffix} #{tag}",
    points_possible: 20,
    submission_types: "online_text_entry",
    moderated_grading: true,
    grader_count: 2,
    final_grader:,
    workflow_state: "published"
  )
  sub1 = asg.submit_homework(s1, submission_type: "online_text_entry", body: "s1 essay")
  sub2 = asg.submit_homework(s2, submission_type: "online_text_entry", body: "s2 essay")

  rubric = course.rubrics.create!(
    title: "Mod Rubric #{suffix}", points_possible: 20,
    data: [{ id: "c1", description: "Depth", points: 20, ratings: [{ id: "r1", description: "Full", points: 20 }, { id: "r2", description: "None", points: 0 }] }]
  )
  ra = rubric.associate_with(asg, course, purpose: "grading", use_for_grading: true)

  # s1 has 2 provisional grades, selection chooses pg1_b (score 18), plus a provisional comment & rubric assessment
  pg1_a = sub1.provisional_grades.create!(scorer: grader2, score: 15, grade: "15", graded_at: Time.now.utc)
  pg1_b = sub1.provisional_grades.create!(scorer: final_grader, score: 18, grade: "18", graded_at: Time.now.utc, final: true)
  sub1.submission_comments.create!(author: final_grader, comment: "Great final draft", provisional_grade: pg1_b)
  ra.assess(assessor: final_grader, user: s1, artifact: pg1_b, assessment: { assessment_type: "provisional_grade", criterion_c1: { points: "18", comments: "Strong" } })
  sel = asg.moderated_grading_selections.find_or_initialize_by(student: s1)
  sel.update!(provisional_grade: pg1_b)

  # s2 has 1 provisional grade (not in moderation set -> auto-selected!)
  pg2 = sub2.provisional_grades.create!(scorer: grader2, score: 14, grade: "14", graded_at: Time.now.utc)

  { course: course.id, asg: asg.id, sub1: sub1.id, sub2: sub2.id, pg1_b: pg1_b.id, pg2: pg2.id }
end

rails_set = make_course(root, tag, "R", final_grader, grader2, s1, s2)
rust_set = make_course(root, tag, "U", final_grader, grader2, s1, s2)

puts({
  final_grader: { id: final_grader.id, t: t_final },
  grader2: { id: grader2.id, t: t_g2 },
  s1: { id: s1.id, t: t_s1 },
  s2: { id: s2.id, t: t_s2 },
  rails: rails_set,
  rust: rust_set
}.to_json)
