# frozen_string_literal: true

# Seeds fixture courses covering weighted groups, drop rules, grading periods,
# excused, late policy, and differentiated assignments; snapshots Rails'
# GradeCalculator output on `scores` & `score_metadata`, clears those rows, and
# prints JSON for the shell driver to invoke Rust `grade_calc_run` and compare.

require "json"

def snapshot_scores(course)
  eids = course.enrollments.where(type: %w[StudentEnrollment StudentViewEnrollment]).pluck(:id)
  rows = Score.where(enrollment_id: eids).order(:enrollment_id, :course_score, :grading_period_id, :assignment_group_id).map do |s|
    meta = ScoreMetadata.find_by(score_id: s.id)&.calculation_details
    if meta.is_a?(Hash)
      meta = {
        "current" => { "dropped" => Array(meta.dig("current", "dropped")).map(&:to_i).sort },
        "final" => { "dropped" => Array(meta.dig("final", "dropped")).map(&:to_i).sort }
      }
    end
    {
      "enrollment_id" => s.enrollment_id,
      "course_score" => s.course_score,
      "grading_period_id" => s.grading_period_id,
      "assignment_group_id" => s.assignment_group_id,
      "workflow_state" => s.workflow_state,
      "root_account_id" => s.root_account_id,
      "current_score" => s.current_score&.round(6),
      "final_score" => s.final_score&.round(6),
      "current_points" => s.current_points&.round(6),
      "final_points" => s.final_points&.round(6),
      "unposted_current_score" => s.unposted_current_score&.round(6),
      "unposted_final_score" => s.unposted_final_score&.round(6),
      "unposted_current_points" => s.unposted_current_points&.round(6),
      "unposted_final_points" => s.unposted_final_points&.round(6),
      "metadata" => meta
    }
  end
  rows
end

def clear_scores(course)
  eids = course.enrollments.where(type: %w[StudentEnrollment StudentViewEnrollment]).pluck(:id)
  sids = Score.where(enrollment_id: eids).pluck(:id)
  ScoreMetadata.where(score_id: sids).delete_all
  Score.where(id: sids).delete_all
end

def make_course(name, weighting: "points")
  c = Course.create!(name: name, course_code: name, workflow_state: "available", group_weighting_scheme: weighting)
  t = User.create!(name: "#{name} Teacher")
  s1 = User.create!(name: "#{name} Student 1")
  s2 = User.create!(name: "#{name} Student 2")
  c.enroll_user(t, "TeacherEnrollment", enrollment_state: "active")
  c.enroll_user(s1, "StudentEnrollment", enrollment_state: "active")
  c.enroll_user(s2, "StudentEnrollment", enrollment_state: "active")
  @teachers ||= {}
  @teachers[c.id] = t
  [c, s1, s2]
end

def grade_sub(asg, user, score:, posted: true, excused: false, workflow_state: "graded")
  sub = asg.submissions.find_or_initialize_by(user_id: user.id)
  sub.score = score
  sub.grade = score&.to_s
  sub.excused = excused
  sub.workflow_state = workflow_state
  sub.posted_at = posted ? Time.now.utc : nil
  sub.grader = @teachers[asg.context_id]
  sub.skip_grade_calc = true
  sub.save!(validate: false)
  sub
end

mode = ARGV[0] || "seed"

if mode == "snapshot"
  course_ids = ARGV[1].split(",").map(&:to_i)
  out = {}
  course_ids.each do |cid|
    c = Course.find(cid)
    out[cid.to_s] = snapshot_scores(c)
  end
  puts "SNAPSHOT=#{out.to_json}"
  exit 0
end

# Clean previous fixture courses if any
Account.default

cases = []

# 1. Unweighted points + unposted/muted + excused + omit_from_final_grade + 0-pt extra credit
c1, s1, s2 = make_course("GC1 Unweighted", weighting: "points")
g1a = c1.assignment_groups.create!(name: "HW")
g1b = c1.assignment_groups.create!(name: "Extra")
a1 = c1.assignments.create!(title: "A1", assignment_group: g1a, points_possible: 100, workflow_state: "published")
a2 = c1.assignments.create!(title: "A2 unposted", assignment_group: g1a, points_possible: 50, workflow_state: "published")
a3 = c1.assignments.create!(title: "A3 excused", assignment_group: g1a, points_possible: 50, workflow_state: "published")
a4 = c1.assignments.create!(title: "A4 omit", assignment_group: g1a, points_possible: 100, omit_from_final_grade: true, workflow_state: "published")
a5 = c1.assignments.create!(title: "A5 ec", assignment_group: g1b, points_possible: 0, workflow_state: "published")
grade_sub(a1, s1, score: 85.0, posted: true)
grade_sub(a2, s1, score: 40.0, posted: false)
grade_sub(a3, s1, score: nil, posted: true, excused: true)
grade_sub(a4, s1, score: 10.0, posted: true)
grade_sub(a5, s1, score: 5.0, posted: true)
grade_sub(a1, s2, score: 70.0, posted: true)
cases << { name: "unweighted_excused_muted_omit_ec", course: c1, users: [s1.id, s2.id] }

# 2. Weighted assignment groups (<100% total weight, 0-pt group, >100% extra credit)
c2, s1, s2 = make_course("GC2 Weighted", weighting: "percent")
g2a = c2.assignment_groups.create!(name: "Exams", group_weight: 50.0)
g2b = c2.assignment_groups.create!(name: "Labs", group_weight: 30.0)
g2c = c2.assignment_groups.create!(name: "Empty", group_weight: 20.0)
b1 = c2.assignments.create!(title: "E1", assignment_group: g2a, points_possible: 100, workflow_state: "published")
b2 = c2.assignments.create!(title: "L1", assignment_group: g2b, points_possible: 50, workflow_state: "published")
b3 = c2.assignments.create!(title: "L2", assignment_group: g2b, points_possible: 50, workflow_state: "published")
b4 = c2.assignments.create!(title: "Z1", assignment_group: g2c, points_possible: 0, workflow_state: "published")
grade_sub(b1, s1, score: 92.0, posted: true)
grade_sub(b2, s1, score: 45.0, posted: true)
grade_sub(b3, s1, score: 30.0, posted: false)
grade_sub(b1, s2, score: 105.0, posted: true)
cases << { name: "weighted_groups_partial_weight", course: c2, users: [s1.id, s2.id] }

# 3. Drop rules (drop_lowest, drop_highest, never_drop, different point values, unpointed group)
c3, s1, s2 = make_course("GC3 Drops", weighting: "percent")
g3a = c3.assignment_groups.create!(name: "Quizzes", group_weight: 60.0)
g3b = c3.assignment_groups.create!(name: "Unpointed", group_weight: 0.0, rules_hash: { drop_lowest: 1 })
d1 = c3.assignments.create!(title: "Q1", assignment_group: g3a, points_possible: 10, workflow_state: "published")
d2 = c3.assignments.create!(title: "Q2", assignment_group: g3a, points_possible: 100, workflow_state: "published")
d3 = c3.assignments.create!(title: "Q3", assignment_group: g3a, points_possible: 100, workflow_state: "published")
d4 = c3.assignments.create!(title: "Q4 never", assignment_group: g3a, points_possible: 50, workflow_state: "published")
d5 = c3.assignments.create!(title: "Q5", assignment_group: g3a, points_possible: 20, workflow_state: "published")
g3a.update!(rules_hash: { drop_lowest: 1, drop_highest: 1, never_drop: [d4.id] })
u1 = c3.assignments.create!(title: "U1", assignment_group: g3b, points_possible: 0, workflow_state: "published")
u2 = c3.assignments.create!(title: "U2", assignment_group: g3b, points_possible: 0, workflow_state: "published")
grade_sub(d1, s1, score: 0.0, posted: true)
grade_sub(d2, s1, score: 5.0, posted: true)
grade_sub(d3, s1, score: 98.0, posted: true)
grade_sub(d4, s1, score: 25.0, posted: true)
grade_sub(d5, s1, score: 18.0, posted: true)
grade_sub(u1, s1, score: 2.0, posted: true)
grade_sub(u2, s1, score: 8.0, posted: true)
grade_sub(d1, s2, score: 8.0, posted: true)
grade_sub(d2, s2, score: 80.0, posted: true)
cases << { name: "drop_rules_bisection_never_drop", course: c3, users: [s1.id, s2.id] }

# 4. Unweighted grading periods
c4, s1, s2 = make_course("GC4 Unweighted GP", weighting: "points")
gpg4 = c4.grading_period_groups.create!(title: "GP4", weighted: false)
now = Time.now.utc
gp4a = gpg4.grading_periods.create!(title: "P1", start_date: now - 30.days, end_date: now - 10.days, close_date: now + 10.days)
gp4b = gpg4.grading_periods.create!(title: "P2", start_date: now - 10.days, end_date: now + 30.days, close_date: now + 40.days)
g4 = c4.assignment_groups.create!(name: "All")
p4a = c4.assignments.create!(title: "P1A", assignment_group: g4, points_possible: 100, due_at: now - 20.days, workflow_state: "published")
p4b = c4.assignments.create!(title: "P2A", assignment_group: g4, points_possible: 50, due_at: now + 5.days, workflow_state: "published")
p4c = c4.assignments.create!(title: "NoDue", assignment_group: g4, points_possible: 50, due_at: nil, workflow_state: "published")
grade_sub(p4a, s1, score: 80.0, posted: true)
grade_sub(p4b, s1, score: 45.0, posted: true)
grade_sub(p4c, s1, score: 25.0, posted: false)
grade_sub(p4a, s2, score: 60.0, posted: true)
cases << { name: "unweighted_grading_periods", course: c4, users: [s1.id, s2.id] }

# 5. Weighted grading periods
c5, s1, s2 = make_course("GC5 Weighted GP", weighting: "points")
gpg5 = c5.grading_period_groups.create!(title: "GP5", weighted: true)
gp5a = gpg5.grading_periods.create!(title: "Q1", start_date: now - 30.days, end_date: now - 10.days, close_date: now + 10.days, weight: 40.0)
gp5b = gpg5.grading_periods.create!(title: "Q2", start_date: now - 10.days, end_date: now + 30.days, close_date: now + 40.days, weight: 60.0)
g5 = c5.assignment_groups.create!(name: "All")
p5a = c5.assignments.create!(title: "Q1A", assignment_group: g5, points_possible: 100, due_at: now - 20.days, workflow_state: "published")
p5b = c5.assignments.create!(title: "Q2A", assignment_group: g5, points_possible: 100, due_at: now + 5.days, workflow_state: "published")
grade_sub(p5a, s1, score: 90.0, posted: true)
grade_sub(p5b, s1, score: 75.0, posted: true)
grade_sub(p5a, s2, score: 80.0, posted: true)
cases << { name: "weighted_grading_periods", course: c5, users: [s1.id, s2.id] }

# 6. Late policy + excused
c6, s1, s2 = make_course("GC6 LatePolicy", weighting: "points")
lp6 = c6.create_late_policy!(
  late_submission_deduction_enabled: true,
  late_submission_deduction: 10.0,
  late_submission_interval: "day",
  late_submission_minimum_percent_enabled: true,
  late_submission_minimum_percent: 50.0,
  missing_submission_deduction_enabled: true,
  missing_submission_deduction: 100.0
)
g6 = c6.assignment_groups.create!(name: "All")
l1 = c6.assignments.create!(title: "Late1", assignment_group: g6, points_possible: 100, due_at: now - 5.days, submission_types: "online_text_entry", workflow_state: "published")
l2 = c6.assignments.create!(title: "Miss1", assignment_group: g6, points_possible: 50, due_at: now - 2.days, submission_types: "online_text_entry", workflow_state: "published")
sub_l1 = l1.submissions.find_or_create_by!(user_id: s1.id)
sub_l1.update!(submitted_at: now - 2.days, score: 90.0, grade: "90", workflow_state: "graded", posted_at: now, grader: @teachers[c6.id])
LatePolicyApplicator.new(c6).process
cases << { name: "late_policy_applied", course: c6, users: [s1.id, s2.id] }

# 7. Differentiated assignments (only_visible_to_overrides)
c7, s1, s2 = make_course("GC7 Overrides", weighting: "points")
g7 = c7.assignment_groups.create!(name: "All")
o1 = c7.assignments.create!(title: "Everyone", assignment_group: g7, points_possible: 100, workflow_state: "published")
o2 = c7.assignments.create!(title: "OnlyS1", assignment_group: g7, points_possible: 100, only_visible_to_overrides: true, workflow_state: "published")
ov = o2.assignment_overrides.create!(set_type: "ADHOC", title: "S1 only", due_at: now + 3.days, due_at_overridden: true)
ov.assignment_override_students.create!(user: s1)
grade_sub(o1, s1, score: 80.0, posted: true)
grade_sub(o2, s1, score: 60.0, posted: true)
grade_sub(o1, s2, score: 80.0, posted: true)
grade_sub(o2, s2, score: 10.0, posted: true) # invisible to s2!
cases << { name: "differentiated_overrides", course: c7, users: [s1.id, s2.id] }

rails_results = {}
meta_cases = []
cases.each do |entry|
  c = entry[:course]
  uids = entry[:users]
  clear_scores(c)
  GradeCalculator.recompute_final_score(uids, c.id)
  rails_results[c.id.to_s] = snapshot_scores(c)
  clear_scores(c)
  meta_cases << { "name" => entry[:name], "course_id" => c.id, "user_ids" => uids }
end

# Also emit LatePolicy direct math vectors
lp_vectors = [
  [true, 10.0, "day", true, 50.0, 80.0, 100.0, 2.5 * 86400, "points", 100.0],
  [true, 10.0, "day", true, 50.0, 80.0, 100.0, 5.0 * 86400, "points", 80.0],
  [true, 5.0, "hour", false, 0.0, 95.0, 200.0, 3700.0, "percent", 25.0],
  [true, 15.0, "day", true, 20.0, 40.0, 50.0, 100.0, "letter_grade", 50.0],
  [true, 10.0, "day", false, 0.0, 10.0, 10.0, 86400.0, "pass_fail", 50.0],
  [false, 10.0, "day", false, 0.0, 80.0, 100.0, 86400.0, "points", 0.0]
].map do |v|
  lp = LatePolicy.new(
    late_submission_deduction_enabled: v[0],
    late_submission_deduction: v[1],
    late_submission_interval: v[2],
    late_submission_minimum_percent_enabled: v[3],
    late_submission_minimum_percent: v[4],
    missing_submission_deduction: v[9]
  )
  {
    "args" => v,
    "points_deducted" => lp.points_deducted(score: v[5], possible: v[6], late_for: v[7], grading_type: v[8]).to_f.round(10),
    "points_for_missing" => lp.points_for_missing(v[6], v[8]).to_f.round(10)
  }
end

puts "DIFF_DATA=#{({ 'cases' => meta_cases, 'rails' => rails_results, 'late_policy' => lp_vectors }).to_json}"
