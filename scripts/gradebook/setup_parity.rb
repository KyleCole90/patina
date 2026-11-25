# frozen_string_literal: true

# Seeds twin fixture courses for the `gradebook` HTTP parity gate (reads + writes).
require "json"

Account.default

RUN_TAG = "#{Time.now.to_i}_#{rand(100000)}"

def make_user(name, email)
  u = User.create!(name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{RUN_TAG}_#{email}", account: Account.default, workflow_state: "active")
  [u, p]
end

def seed_course(label, with_gp: false, with_lp: false, published: true, with_gs: false, with_acc_gp: false)
  c = Course.create!(
    name: "GB #{label}",
    course_code: "GB-#{label}",
    workflow_state: published ? "available" : "created"
  )
  if with_gs
    gs = c.grading_standards.create!(
      title: "Custom Scheme #{label}",
      data: [["High", 0.85], ["Mid", 0.6], ["Low", 0.0]]
    )
    c.update!(grading_standard_id: gs.id, settings: c.settings.merge(allow_final_grade_override: true))
  end
  if with_acc_gp
    gpg = Account.default.grading_period_groups.create!(title: "AccGP #{label}", weighted: true, display_totals_for_all_grading_periods: true)
    gpg.grading_periods.create!(title: "AP1", start_date: 10.days.ago, end_date: 10.days.from_now, close_date: 20.days.from_now, weight: 60.0)
    gpg.grading_periods.create!(title: "AP2", start_date: 11.days.from_now, end_date: 30.days.from_now, close_date: 40.days.from_now, weight: 40.0)
    term = Account.default.enrollment_terms.create!(name: "Term #{label}", grading_period_group: gpg)
    c.update!(enrollment_term: term)
  end
  s1 = c.course_sections.create!(name: "Sec 1")
  s2 = c.course_sections.create!(name: "Sec 2")

  teacher, teacher_p = make_user("Teacher #{label}", "t_#{label}@example.com")
  ta, ta_p = make_user("TA #{label}", "ta_#{label}@example.com")
  st1, st1_p = make_user("Alpha Student #{label}", "s1_#{label}@example.com")
  st2, st2_p = make_user("Beta Student #{label}", "s2_#{label}@example.com")
  st_inactive, _ = make_user("Gamma Inactive #{label}", "s3_#{label}@example.com")

  c.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: s1)
  teacher_lm_p = nil
  teacher_srgb_p = nil
  if label == "read_basic"
    t_lm, t_lm_p = make_user("Teacher LM #{label}", "t_lm_#{label}@example.com")
    c.enroll_user(t_lm, "TeacherEnrollment", enrollment_state: "active", section: s1)
    t_lm.set_preference(:gradebook_version, c.global_id, "learning_mastery")
    teacher_lm_p = t_lm_p.id

    t_srgb, t_srgb_p = make_user("Teacher SRGB #{label}", "t_srgb_#{label}@example.com")
    c.enroll_user(t_srgb, "TeacherEnrollment", enrollment_state: "active", section: s1)
    t_srgb.set_preference(:gradebook_version, c.global_id, "srgb")
    teacher_srgb_p = t_srgb_p.id
  end
  c.enroll_user(ta, "TaEnrollment", enrollment_state: "active", section: s2, limit_privileges_to_course_section: true)
  e1 = c.enroll_user(st1, "StudentEnrollment", enrollment_state: "active", section: s1)
  e2 = c.enroll_user(st2, "StudentEnrollment", enrollment_state: "active", section: s2)
  c.enroll_user(st_inactive, "StudentEnrollment", enrollment_state: "inactive", section: s1)
  obs, obs_p = make_user("Observer #{label}", "obs_#{label}@example.com")
  c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", section: s1, associated_user_id: st1.id)
  c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", section: s2, associated_user_id: st2.id)

  ag = c.assignment_groups.create!(name: "Assignments")
  asg1 = c.assignments.create!(title: "HW 1", assignment_group: ag, points_possible: 100, workflow_state: "published", due_at: 2.days.ago)
  asg2 = c.assignments.create!(title: "HW 2", assignment_group: ag, points_possible: 50, workflow_state: "published", due_at: 2.days.from_now)

  sub1 = asg1.submissions.find_or_initialize_by(user_id: st1.id)
  sub1.update!(score: 90.0, grade: "90", workflow_state: "graded", posted_at: Time.now.utc, grader_id: teacher.id)
  sub2 = asg1.submissions.find_or_initialize_by(user_id: st2.id)
  sub2.update!(score: 75.0, grade: "75", workflow_state: "graded", posted_at: Time.now.utc, grader_id: teacher.id, excused: true)

  col1 = c.custom_gradebook_columns.create!(title: "Notes", position: 1, teacher_notes: true)
  col2 = c.custom_gradebook_columns.create!(title: "Hidden Col", position: 2, hidden: true)
  col1.custom_gradebook_column_data.create!(user_id: st1.id, content: "Note S1")
  col1.custom_gradebook_column_data.create!(user_id: st2.id, content: "Note S2")
  col1.custom_gradebook_column_data.create!(user_id: st_inactive.id, content: "Note Inactive")

  flt = c.gradebook_filters.create!(user: teacher, name: "My Filter", payload: { "modules" => ["1"] })
  other_flt = c.gradebook_filters.create!(user: ta, name: "TA Filter", payload: { "sections" => [s2.id.to_s] })

  # Override score on e1
  sc = Score.find_or_create_by!(enrollment: e1, course_score: true)
  sc.update!(current_score: 90.0, final_score: 90.0, override_score: 95.5)

  gp_id = nil
  if with_gp
    gpg = c.grading_period_groups.create!(title: "GP #{label}")
    gp = gpg.grading_periods.create!(title: "Period 1", start_date: 10.days.ago, end_date: 10.days.from_now, close_date: 20.days.from_now)
    gp_id = gp.id
    sub1.update_column(:grading_period_id, gp.id)
    sub2.update_column(:grading_period_id, gp.id)
  end

  if with_lp
    c.create_late_policy!(
      late_submission_deduction_enabled: false,
      late_submission_deduction: 10.0,
      late_submission_interval: "day",
      late_submission_minimum_percent_enabled: true,
      late_submission_minimum_percent: 50.0,
      missing_submission_deduction_enabled: false,
      missing_submission_deduction: 100.0
    )
  end

  # Gradebook upload for data endpoint
  prog = Progress.create!(context: c, user: teacher, tag: "gradebook_upload", workflow_state: "completed")
  upload = GradebookUpload.create!(course: c, user: teacher, progress: prog, gradebook: { "rows" => [{ "student" => "Alpha Student" }] })

  {
    "course_id" => c.id,
    "teacher_id" => teacher.id,
    "teacher_p" => teacher_p.id,
    "teacher_lm_p" => teacher_lm_p,
    "teacher_srgb_p" => teacher_srgb_p,
    "ta_id" => ta.id,
    "ta_p" => ta_p.id,
    "st1_id" => st1.id,
    "st1_p" => st1_p.id,
    "st2_id" => st2.id,
    "st2_p" => st2_p.id,
    "obs_p" => obs_p.id,
    "st_inactive_id" => st_inactive.id,
    "asg1_id" => asg1.id,
    "ag_id" => ag.id,
    "col1_id" => col1.id,
    "col2_id" => col2.id,
    "flt_id" => flt.id,
    "other_flt_id" => other_flt.id,
    "gp_id" => gp_id,
    "upload_id" => upload.id
  }
end

# Read fixtures + twin write fixtures (A for Rails, B for Rust)
fx = {
  "read_basic" => seed_course("read_basic", with_gp: false, with_lp: false, published: true),
  "read_gp_lp" => seed_course("read_gp_lp", with_gp: true, with_lp: true, published: true),
  "read_gs" => seed_course("read_gs", with_gs: true, published: true),
  "read_acc_gp" => seed_course("read_acc_gp", with_acc_gp: true, published: true),
  "write_rails" => seed_course("write_rails", with_gp: false, with_lp: false, published: false),
  "write_rust" => seed_course("write_rust", with_gp: false, with_lp: false, published: false),
  "write_lp_rails" => seed_course("write_lp_rails", with_gp: false, with_lp: true, published: false),
  "write_lp_rust" => seed_course("write_lp_rust", with_gp: false, with_lp: true, published: false),
}

puts "FIXTURES=#{fx.to_json}"
