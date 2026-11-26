# Seeds canvas_test_$SLOT for gate 1 of wave 10 submissions-writes:
# two identical worlds (one for Rails, one for Rust), printed as JSON.
require "json"
tag = "w10sw#{Time.now.to_i}#{rand(1000)}"
root = Account.default
root.enable_feature!(:discussion_checkpoints)
b = DeveloperKey.default.developer_key_account_bindings.find_or_initialize_by(account: root)
b.update!(workflow_state: "on")

def mk(root, tag, name)
  u = User.create!(name:, short_name: name, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{tag}_#{name}", password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

admin, _ = mk(root, tag, "admin")
root.account_users.create!(user: admin)
custom_status = root.custom_grade_statuses.create!(color: "#BBB", created_by: admin, name: "y#{rand(99999)}")

out = {}
%w[rails rust].each do |side|
  teacher, ttok = mk(root, tag, "#{side}teach")
  student, stok = mk(root, tag, "#{side}stud")
  student2, _ = mk(root, tag, "#{side}stud2")
  outsider, otok = mk(root, tag, "#{side}out")

  c = Course.create!(account: root, name: "W10SW #{side}", workflow_state: "available")
  c.enable_feature!(:peer_review_allocation_and_grading)
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")

  pts = c.assignments.create!(title: "pts", points_possible: 10, grading_type: "points", submission_types: "online_text_entry")
  letter = c.assignments.create!(title: "letter", points_possible: 15, grading_type: "letter_grade", submission_types: "online_text_entry")
  pct = c.assignments.create!(title: "pct", points_possible: 20, grading_type: "percent", submission_types: "online_text_entry")
  pf = c.assignments.create!(title: "pf", points_possible: 10, grading_type: "pass_fail", submission_types: "online_text_entry")

  # Numeric grading scheme
  std = c.grading_standards.create!(
    title: "num_#{side}",
    standard_data: {
      a: { name: "5", value: "90" },
      b: { name: "4", value: "70" },
      c: { name: "3", value: "50" },
      d: { name: "Revision", value: "25" },
      e: { name: "U", value: "0" }
    }
  )
  num_letter = c.assignments.create!(title: "num_letter", points_possible: 15, grading_type: "letter_grade", grading_standard: std)

  # Anonymous grading
  anon_asg = c.assignments.create!(title: "anon", points_possible: 15, grading_type: "letter_grade", anonymous_grading: true)
  anon_sub = anon_asg.submission_for_student(student)
  anon_sub.save!

  # Group assignment (shared grading)
  gcat = c.group_categories.create!(name: "G #{side}")
  grp = c.groups.create!(name: "G1", group_category: gcat)
  grp.add_user(student, "accepted")
  grp.add_user(student2, "accepted")
  group_asg = c.assignments.create!(title: "grp", points_possible: 10, group_category: gcat, grade_group_students_individually: false)

  # Late policy course
  c_late = Course.create!(account: root, name: "W10SW Late #{side}", workflow_state: "available")
  c_late.enroll_teacher(teacher, enrollment_state: "active")
  c_late.enroll_student(student, enrollment_state: "active")
  c_late.create_late_policy!(
    late_submission_deduction_enabled: true,
    late_submission_deduction: 10,
    late_submission_interval: "day",
    missing_submission_deduction_enabled: true,
    missing_submission_deduction: 100
  )
  now_t = Time.zone.now.change(usec: 0)
  late_asg = c_late.assignments.create!(title: "late", points_possible: 100, grading_type: "points", submission_types: "online_text_entry", due_at: now_t - 50.hours)
  late_asg.submit_homework(student, body: "late work", submission_type: "online_text_entry", submitted_at: now_t)

  # Manual post policy + unposted auto policy for web comment auto-post
  auto_unposted = c.assignments.create!(title: "auto_unposted", points_possible: 10, submission_types: "online_text_entry")
  auto_unposted.submit_homework(student, body: "hi", submission_type: "online_text_entry")

  # Deleted submission assignment
  del_asg = c.assignments.create!(title: "del", points_possible: 10, grading_type: "points")
  del_asg.submissions.find_by(user: student).destroy

  # Unpublished assignment
  unpub = c.assignments.create!(title: "unpub", points_possible: 10, workflow_state: "unpublished")

  # Checkpointed discussion
  cp_asg = c.assignments.create!(title: "cp", points_possible: 15, has_sub_assignments: true, submission_types: "discussion_topic")
  cp_asg.sub_assignments.create!(context: c, sub_assignment_tag: "reply_to_topic", points_possible: 10, due_at: 2.days.from_now)
  cp_asg.sub_assignments.create!(context: c, sub_assignment_tag: "reply_to_entry", points_possible: 5, due_at: 3.days.from_now)
  c.discussion_topics.create!(assignment: cp_asg, reply_to_entry_required_count: 1)

  out[side] = {
    course: c.id,
    c_late: c_late.id,
    teacher: teacher.id,
    student: student.id,
    student2: student2.id,
    pts: pts.id,
    letter: letter.id,
    pct: pct.id,
    pf: pf.id,
    num_letter: num_letter.id,
    anon_asg: anon_asg.id,
    anon_id: anon_sub.anonymous_id,
    group_asg: group_asg.id,
    late_asg: late_asg.id,
    auto_unposted: auto_unposted.id,
    del_asg: del_asg.id,
    unpub: unpub.id,
    cp_asg: cp_asg.id,
    custom_status: custom_status.id,
    ttok:, stok:, otok:,
    tlogin: "#{tag}_#{side}teach",
    slogin: "#{tag}_#{side}stud",
    ologin: "#{tag}_#{side}out"
  }
end
puts "SEED#{out.to_json}"
