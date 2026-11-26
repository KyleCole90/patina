# frozen_string_literal: true
require "json"

account = Account.default
account.disable_feature!(:assignments_2_student)
account.save!

course = Course.create!(name: "Classic Student Parity", account: account)
course.offer!
sec1 = course.default_section
sec2 = course.course_sections.create!(name: "Section 2")

teacher = User.create!(name: "Teacher One", short_name: "Teacher One")
teacher.pseudonyms.create!(unique_id: "cs_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "Student One", short_name: "Student One")
student.pseudonyms.create!(unique_id: "cs_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", section: sec2, enrollment_state: "active")

observer = User.create!(name: "Observer One", short_name: "Observer One")
observer.pseudonyms.create!(unique_id: "cs_observer_#{Process.pid}@example.com", account: account)
obs_enr = course.enroll_user(observer, "ObserverEnrollment", section: sec2, enrollment_state: "active")
obs_enr.update!(associated_user_id: student.id)

outsider = User.create!(name: "Outsider One", short_name: "Outsider One")
outsider.pseudonyms.create!(unique_id: "cs_outsider_#{Process.pid}@example.com", account: account)

# 1. Plain multi-type assignment with allowed_extensions
a_plain = course.assignments.create!(
  title: "Plain Multi",
  description: "<p>Submit your work.</p>",
  points_possible: 10,
  due_at: Time.now.utc + 2.days,
  submission_types: "online_upload,online_text_entry,online_url",
  allowed_extensions: ["txt", "pdf"],
  omit_from_final_grade: true,
  workflow_state: "published"
)

# 2. Submitted + graded + commented + proxy + attempts
a_sub = course.assignments.create!(
  title: "Submitted Graded",
  points_possible: 20,
  due_at: Time.now.utc - 1.day,
  submission_types: "online_upload,online_text_entry",
  allowed_attempts: 2,
  workflow_state: "published"
)
att = Attachment.create!(context: student, filename: "hw.txt", display_name: "hw.txt", content_type: "text/plain", file_state: "available")
sub = a_sub.submit_homework(student, submission_type: "online_upload", attachments: [att])
a_sub.grade_student(student, score: 18, grader: teacher)
sub.reload
sub.update!(attempt: 2, posted_at: Time.now.utc, proxy_submitter: teacher)
sub.add_comment(author: teacher, comment: "Nice job!")

# 3. Muted (post_manually) with comment
a_muted = course.assignments.create!(
  title: "Muted Assignment",
  points_possible: 15,
  submission_types: "online_url",
  workflow_state: "published"
)
sub_m = a_muted.submit_homework(student, submission_type: "online_url", url: "https://example.com/work")
sub_m.add_comment(author: teacher, comment: "Hidden comment")
a_muted.mute!

# 4. Group assignment (individually graded)
gc = GroupCategory.create!(name: "Project Groups", context: course)
grp = gc.groups.create!(name: "Group A", context: course)
grp.users << student
a_group_ind = course.assignments.create!(
  title: "Group Individual",
  submission_types: "online_upload,online_text_entry,online_url",
  group_category: gc,
  grade_group_students_individually: true,
  workflow_state: "published"
)

# 5. Group assignment (group graded)
a_group_all = course.assignments.create!(
  title: "Group Shared",
  submission_types: "online_text_entry",
  group_category: gc,
  grade_group_students_individually: false,
  workflow_state: "published"
)

# 6. Past-locked (can_view = true)
a_past_lock = course.assignments.create!(
  title: "Past Locked",
  points_possible: 5,
  due_at: Time.now.utc - 3.days,
  lock_at: Time.now.utc - 1.day,
  submission_types: "online_text_entry",
  workflow_state: "published"
)

# 7. Future-locked (can_view = false -> @show_locked_page) with section override
a_future_lock = course.assignments.create!(
  title: "Future Locked",
  points_possible: 12,
  due_at: Time.now.utc + 10.days,
  unlock_at: Time.now.utc + 5.days,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
a_future_lock.assignment_overrides.create!(
  set: sec2,
  due_at: Time.now.utc + 11.days,
  due_at_overridden: true,
  unlock_at: Time.now.utc + 3.days,
  unlock_at_overridden: true,
  lock_at: Time.now.utc + 12.days,
  lock_at_overridden: true
)

# 8. On-paper (no submit button)
a_paper = course.assignments.create!(
  title: "On Paper",
  points_possible: 10,
  submission_types: "on_paper",
  workflow_state: "published"
)

# 9. Unpublished course (refused for student)
unpub_course = Course.create!(name: "Unpublished Course", account: account)
unpub_course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
a_unpub = unpub_course.assignments.create!(title: "Unpub Course Asg", workflow_state: "published")

fixtures = {
  course_id: course.id,
  unpub_course_id: unpub_course.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
  observer: observer.pseudonym.id,
  outsider: outsider.pseudonym.id,
  assignments: {
    plain: a_plain.id,
    submitted: a_sub.id,
    muted: a_muted.id,
    group_ind: a_group_ind.id,
    group_all: a_group_all.id,
    past_lock: a_past_lock.id,
    future_lock: a_future_lock.id,
    on_paper: a_paper.id,
  },
  unpub_assignment_id: a_unpub.id,
}
puts "CS_FIXTURES=#{fixtures.to_json}"
