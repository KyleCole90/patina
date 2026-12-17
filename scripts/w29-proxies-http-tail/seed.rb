# frozen_string_literal: true

# Gate 1 seed for w29-proxies-http-tail:
# - static files (multi-range, 416, throttle-before-static)
# - oversized bodies (>16/32/64 MiB: login, API JSON, gradebook multipart, signed files_api)
# - tabs full_url non-default port (:3000)
# - quiz hard-lock wide deadline adapters (override lock_at, enrollment state_valid_until)

root = Account.default
root.update!(name: "Root Account")

mkuser = lambda do |name, email|
  u = User.create!(name: name)
  u.update!(workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email, password: "password123", password_confirmation: "password123")
  [u, p]
end

admin, admin_p = mkuser.("Admin One", "admin@example.com")
root.account_users.create!(user: admin)
teacher, teacher_p = mkuser.("Teacher One", "teacher@example.com")
student, student_p = mkuser.("Student One", "student@example.com")
outsider, outsider_p = mkuser.("Outsider One", "outsider@example.com")

course = root.courses.create!(name: "Parity Tail Course")
course.offer!
course.enroll_teacher(teacher).accept!
stu_enroll = course.enroll_student(student)
stu_enroll.accept!

group_cat = course.group_categories.create!(name: "Teams")
group = course.groups.create!(name: "Team Alpha", group_category: group_cat)
group.add_user(student)

# Pre-created unattached Attachment + signed local upload Policy/Signature
root_folder = Folder.root_folders(course).first || Folder.create!(name: "course files", context: course)
att = course.attachments.create!(
  filename: "big.bin",
  display_name: "big.bin",
  content_type: "application/octet-stream",
  folder: root_folder,
  user: teacher,
  workflow_state: "unattached"
)
policy_json = { attachment_id: att.id, expiration: "2026-05-04T12:30:00Z" }.to_json
policy_str = Base64.strict_encode64(policy_json)
sig_str = Base64.strict_encode64(OpenSSL::HMAC.digest("sha1", Attachment.shared_secret, policy_str))

# Quiz 1: wide override lock_at / due_at / unlock_at (> chrono max year 262142)
wide_ov_quiz = course.quizzes.create!(
  title: "Wide Override Lock Quiz",
  quiz_type: "assignment",
  points_possible: 5,
  time_limit: nil
)
wide_ov_quiz.quiz_questions.create!(
  position: 1,
  saving_user: teacher,
  question_data: {
    question_name: "Q1",
    question_type: "short_answer_question",
    question_text: "2+2?",
    points_possible: 5,
    answers: [{ text: "4", weight: 100 }]
  }
)
wide_ov_quiz.generate_quiz_data
wide_ov_quiz.publish!
ov = AssignmentOverride.create!(
  quiz: wide_ov_quiz,
  assignment: wide_ov_quiz.assignment,
  set_type: "ADHOC",
  title: "Wide Student",
  due_at_overridden: true,
  lock_at_overridden: true,
  unlock_at_overridden: true
)
ov.assignment_override_students.create!(user: student)
ov.update_columns(
  due_at: Time.utc(294275, 12, 30, 12, 0, 0),
  lock_at: Time.utc(294275, 12, 31, 23, 59, 59, 123456),
  unlock_at: Time.utc(1582, 10, 4, 0, 0, 0)
)

# Quiz 2: disable_timer_autosubmission + active enrollment state_valid_until > chrono max year
wide_enroll_quiz = course.quizzes.create!(
  title: "Wide Enrollment Valid Until Quiz",
  quiz_type: "practice_quiz",
  time_limit: 10,
  disable_timer_autosubmission: true
)
wide_enroll_quiz.quiz_questions.create!(
  position: 1,
  saving_user: teacher,
  question_data: {
    question_name: "Q1",
    question_type: "short_answer_question",
    question_text: "hello?",
    points_possible: 1,
    answers: [{ text: "world", weight: 100 }]
  }
)
wide_enroll_quiz.generate_quiz_data
wide_enroll_quiz.publish!
stu_enroll.enrollment_state.update_column(:state_valid_until, Time.utc(294275, 12, 31, 23, 59, 59))

puts({
  root: root.id,
  admin: admin.id, admin_p: admin_p.id,
  teacher: teacher.id, teacher_p: teacher_p.id,
  student: student.id, student_p: student_p.id,
  outsider: outsider.id, outsider_p: outsider_p.id,
  course: course.id,
  group: group.id,
  att: att.id,
  policy: policy_str,
  signature: sig_str,
  wide_ov_quiz: wide_ov_quiz.id,
  wide_enroll_quiz: wide_enroll_quiz.id
}.to_json)
