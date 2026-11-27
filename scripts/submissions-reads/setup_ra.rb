# Seeds canvas_test_$SLOT for rubric_assessments#create
# (peer_review, self_assessment, learning_outcome_results, use_for_grading, provisional+LO).
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  tok = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token
  [u, p.id, tok]
end

teacher, pt, tt = mk(root, "Tess Teacher", tag)
s1, p1, t1 = mk(root, "Sam One", tag)
s2, p2, t2 = mk(root, "Sue Two", tag)
s3, p3, t3 = mk(root, "Sid Three", tag)
outsider, pout, tout = mk(root, "Otto Outsider", tag)

course = root.courses.create!(name: "RA #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course.enroll_student(s3, enrollment_state: "active")

outcome = LearningOutcome.create!(
  context: course,
  short_description: "Critical Thinking #{tag}",
  data: {
    rubric_criterion: {
      mastery_points: 3,
      points_possible: 5,
      ratings: [
        { description: "Exceeds", points: 5 },
        { description: "Meets", points: 3 },
        { description: "Below", points: 0 }
      ]
    }
  }
)

def make_pair(course, tag, suffix, teacher, s1, s2, _s3, outcome)
  # 1. Peer review assignment with rubric
  asg_pr = course.assignments.create!(
    title: "PR #{suffix} #{tag}", points_possible: 10, submission_types: "online_text_entry",
    peer_reviews: true, workflow_state: "published"
  )
  asg_pr.submit_homework(s1, submission_type: "online_text_entry", body: "s1 work")
  asg_pr.submit_homework(s2, submission_type: "online_text_entry", body: "s2 work")
  r_pr = course.rubrics.create!(
    title: "PR Rubric #{suffix}", points_possible: 10,
    data: [{ id: "c1", description: "Quality", points: 10, ratings: [{ id: "r1", description: "Good", points: 10 }, { id: "r2", description: "Bad", points: 0 }] }]
  )
  ra_pr = r_pr.associate_with(asg_pr, course, purpose: "grading", use_for_grading: false)
  asg_pr.assign_peer_review(s2, s1)

  # 2. Self-assessment assignment with rubric
  asg_sa = course.assignments.create!(
    title: "SA #{suffix} #{tag}", points_possible: 10, submission_types: "online_text_entry",
    rubric_self_assessment_enabled: true, workflow_state: "published"
  )
  asg_sa.submit_homework(s1, submission_type: "online_text_entry", body: "s1 sa work")
  ra_sa = r_pr.associate_with(asg_sa, course, purpose: "grading", use_for_grading: false)

  # 3. Grading assignment with learning-outcome-aligned rubric (use_for_grading: true)
  asg_lo = course.assignments.create!(
    title: "LO #{suffix} #{tag}", points_possible: 5, submission_types: "online_text_entry",
    workflow_state: "published"
  )
  asg_lo.submit_homework(s1, submission_type: "online_text_entry", body: "s1 lo work")
  r_lo = course.rubrics.create!(
    title: "LO Rubric #{suffix}", points_possible: 5,
    data: [{
      id: "clo1", description: outcome.short_description, points: 5, mastery_points: 3, learning_outcome_id: outcome.id,
      ratings: [{ id: "rl1", description: "Exceeds", points: 5 }, { id: "rl2", description: "Meets", points: 3 }, { id: "rl3", description: "Below", points: 0 }]
    }]
  )
  ra_lo = r_lo.associate_with(asg_lo, course, purpose: "grading", use_for_grading: true)
  asg_lo.learning_outcome_alignments.create!(context: course, learning_outcome: outcome, tag_type: "learning_outcome", workflow_state: "active")

  # 4. Moderated provisional grading assignment with LO rubric
  asg_mod = course.assignments.create!(
    title: "ModLO #{suffix} #{tag}", points_possible: 5, submission_types: "online_text_entry",
    moderated_grading: true, grader_count: 2, final_grader: teacher, workflow_state: "published"
  )
  asg_mod.submit_homework(s1, submission_type: "online_text_entry", body: "s1 mod work")
  ra_mod = r_lo.associate_with(asg_mod, course, purpose: "grading", use_for_grading: true)
  asg_mod.learning_outcome_alignments.create!(context: course, learning_outcome: outcome, tag_type: "learning_outcome", workflow_state: "active")

  {
    asg_pr: asg_pr.id, ra_pr: ra_pr.id,
    asg_sa: asg_sa.id, ra_sa: ra_sa.id,
    asg_lo: asg_lo.id, ra_lo: ra_lo.id,
    asg_mod: asg_mod.id, ra_mod: ra_mod.id
  }
end

rails_set = make_pair(course, tag, "R", teacher, s1, s2, s3, outcome)
rust_set = make_pair(course, tag, "U", teacher, s1, s2, s3, outcome)

puts({
  course: course.id,
  teacher: { id: teacher.id, p: pt, t: tt },
  s1: { id: s1.id, p: p1, t: t1 },
  s2: { id: s2.id, p: p2, t: t2 },
  s3: { id: s3.id, p: p3, t: t3 },
  out: { id: outsider.id, p: pout, t: tout },
  outcome: outcome.id,
  rails: rails_set,
  rust: rust_set
}.to_json)
