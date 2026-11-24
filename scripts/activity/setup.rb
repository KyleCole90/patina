# frozen_string_literal: true
# Seeds slot DB for the shared-activity differential test.
# Prints one JSON object to stdout with all IDs and tokens.

require "json"

account = Account.default
account.save! if account.new_record?

def make_user_with_token(account, name, email)
  user = User.create!(name: name)
  p = user.pseudonyms.create!(
    unique_id: email,
    password: "password123",
    password_confirmation: "password123",
    account: account
  )
  token = user.access_tokens.create!(purpose: "activity_diff").full_token
  [user, p, token]
end

admin, admin_p, admin_tok = make_user_with_token(account, "Activity Admin", "act_admin@example.com")
account.account_users.create!(user: admin)

teacher, teacher_p, teacher_tok = make_user_with_token(account, "Activity Teacher", "act_teacher@example.com")
student1, student1_p, student1_tok = make_user_with_token(account, "Activity Student1", "act_s1@example.com")
student2, student2_p, student2_tok = make_user_with_token(account, "Activity Student2", "act_s2@example.com")
student3, student3_p, student3_tok = make_user_with_token(account, "Activity Student3", "act_s3@example.com")
student4, student4_p, student4_tok = make_user_with_token(account, "Activity Student4", "act_s4@example.com")
deleted_user, _del_p, deleted_tok = make_user_with_token(account, "Deleted Enrolled", "act_del@example.com")

course = account.courses.create!(
  name: "Activity Course",
  course_code: "ACT101",
  sis_source_id: "ACT-SIS-101"
)
course.offer!

section1 = course.course_sections.first || course.course_sections.create!(name: "Section 1")
section2 = course.course_sections.create!(name: "Section 2")

# Unpublished course for 401/403 negative control
unpub = account.courses.create!(name: "Unpublished Course", course_code: "UNPUB1")
unpub_e = unpub.enroll_student(student4, enrollment_state: "active")

# Public course where deleted_user has ONLY a deleted enrollment
pub_course = account.courses.create!(name: "Public Course", course_code: "PUB1", is_public: true)
pub_course.offer!
del_e = pub_course.enroll_student(deleted_user, enrollment_state: "active")
del_e.destroy

# Enrollments in main course
t_e = course.enroll_teacher(teacher, enrollment_state: "active", section: section1)
s1_e = course.enroll_student(student1, enrollment_state: "active", section: section1)
s2_e1 = course.enroll_student(student2, enrollment_state: "active", section: section1)
s2_e2 = course.enroll_student(student2, enrollment_state: "active", section: section2, allow_multiple_enrollments: true)
s3_e = course.enroll_student(student3, enrollment_state: "active", section: section1)
s4_e = course.enroll_student(student4, enrollment_state: "active", section: section1)

# Pre-seed student2's second enrollment with 39 minutes total_activity_time (2340s)
Enrollment.where(id: s2_e2.id).update_all(total_activity_time: 2340)

# Create an assignment so overrides route returns 200
assignment = course.assignments.create!(title: "HW 1", workflow_state: "published")

# Ensure all enrollments start with last_activity_at = NULL
Enrollment.update_all(last_activity_at: nil)

puts({
  account_id: account.id,
  course_id: course.id,
  course_sis: course.sis_source_id,
  section1_id: section1.id,
  section2_id: section2.id,
  unpub_course_id: unpub.id,
  pub_course_id: pub_course.id,
  assignment_id: assignment.id,
  admin_id: admin.id,
  admin_token: admin_tok,
  teacher_id: teacher.id,
  teacher_pseudonym_id: teacher_p.id,
  teacher_token: teacher_tok,
  student1_id: student1.id,
  student1_token: student1_tok,
  student2_id: student2.id,
  student2_token: student2_tok,
  student3_id: student3.id,
  student3_token: student3_tok,
  student4_id: student4.id,
  student4_token: student4_tok,
  deleted_user_id: deleted_user.id,
  deleted_token: deleted_tok,
  enrollments: {
    teacher: t_e.id,
    student1: s1_e.id,
    student2_a: s2_e1.id,
    student2_b: s2_e2.id,
    student3: s3_e.id,
    student4: s4_e.id,
    unpub_s4: unpub_e.id,
    deleted: del_e.id
  }
}.to_json)
