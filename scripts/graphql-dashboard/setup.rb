# frozen_string_literal: true
# Seeds deterministic fixtures in the slot DB for graphql-dashboard HTTP parity
# tests (all 7 Wave 5 operations: notifications, course work, courses,
# announcements, instructors, course statistics, widget config writes).

require "json"

tag = "gqldash_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user(root, name, sortable_name, email)
  u = User.create!(name:, short_name: name, sortable_name:)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p]
end

student, student_p = make_user(root, "Dash Student", "Student, Dash", "#{tag}_student@example.com")
teacher1, teacher1_p = make_user(root, "Alpha Teacher", "Teacher, Alpha", "#{tag}_t1@example.com")
teacher2, teacher2_p = make_user(root, "Beta Teacher", "Teacher, Beta", "#{tag}_t2@example.com")
ta1, ta1_p = make_user(root, "Gamma TA", "TA, Gamma", "#{tag}_ta1@example.com")
observer, observer_p = make_user(root, "Dash Observer", "Observer, Dash", "#{tag}_obs@example.com")
outsider, outsider_p = make_user(root, "Dash Outsider", "Outsider, Dash", "#{tag}_out@example.com")
# Twin students for write parity on UpdateWidgetDashboardConfig
w_rails_u, w_rails_p = make_user(root, "Write Rails", "Rails, Write", "#{tag}_wr@example.com")
w_rust_u, w_rust_p = make_user(root, "Write Rust", "Rust, Write", "#{tag}_wu@example.com")

# Courses
c1 = root.courses.create!(name: "Course One", course_code: "CS101", workflow_state: "available")
c2 = root.courses.create!(name: "Course Two", course_code: "MATH201", workflow_state: "available")
c_inv = root.courses.create!(name: "Invited Course", course_code: "ART100", workflow_state: "available")
c_unpub = root.courses.create!(name: "Unpublished Course", course_code: "DRAFT1", workflow_state: "created")

sec1 = c1.course_sections.create!(name: "Section 1")
sec2 = c1.course_sections.create!(name: "Section 2")

c1.enroll_teacher(teacher1, enrollment_state: "active", section: sec1)
c1.enroll_teacher(teacher2, enrollment_state: "active", section: sec2)
c1.enroll_ta(ta1, enrollment_state: "active", section: sec1)
c1.enroll_student(student, enrollment_state: "active", section: sec1)
c1.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

c2.enroll_teacher(teacher1, enrollment_state: "active")
c2.enroll_student(student, enrollment_state: "active")
c2.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

# Invited enrollment for GetDashboardNotifications
inv = c_inv.enroll_student(student, enrollment_state: "invited")

# Unpublished course enrollment (should be excluded for student in dashboard)
c_unpub.enroll_student(student, enrollment_state: "active")
c_unpub.enroll_teacher(teacher1, enrollment_state: "active")

# Course nickname + favorite course + group for GetUserCourses
student.set_preference(:course_nicknames, c1.id, "My CS Course")
student.favorites.create!(context: c1)
gc = c1.group_categories.create!(name: "Study Groups")
grp = gc.groups.create!(name: "Dash Study Group", context: c1)
grp.add_user(student)

# Account notifications (active + role-targeted + dismissed)
an_all = AccountNotification.create!(
  account: root,
  user: teacher1,
  subject: "Campus Notice",
  message: "Library hours extended",
  icon: "warning",
  start_at: 2.days.ago,
  end_at: 5.days.from_now
)
an_student = AccountNotification.create!(
  account: root,
  user: teacher1,
  subject: "Student Only Notice",
  message: "Register for spring",
  icon: "calendar",
  start_at: 1.day.ago,
  end_at: 3.days.from_now
)
an_student.account_notification_roles.create!(role: Role.get_built_in_role("StudentEnrollment", root_account_id: root.id))
an_dismissed = AccountNotification.create!(
  account: root,
  user: teacher1,
  subject: "Dismissed Notice",
  message: "Already closed",
  icon: "information",
  start_at: 2.days.ago,
  end_at: 4.days.from_now
)
student.set_preference(:closed_notifications, [an_dismissed.id])

# Section-overridden assignment to verify dueAt override parity
a_sec_ov = c1.assignments.create!(
  title: "Section 1 Only Lab",
  points_possible: 30.0,
  submission_types: "online_text_entry",
  due_at: 5.days.from_now.change(usec: 0),
  workflow_state: "published",
  only_visible_to_overrides: true
)
a_sec_ov.assignment_overrides.create!(
  set_type: "CourseSection",
  set_id: sec1.id,
  due_at: 6.days.from_now.change(usec: 0),
  due_at_overridden: true
)

# Assignments & Submissions for GetUserCourseWork & GetUserCourseStatistics
a_due = c1.assignments.create!(
  title: "Upcoming Essay",
  points_possible: 50.0,
  submission_types: "online_text_entry",
  due_at: 2.days.from_now.change(usec: 0),
  workflow_state: "published"
)
a_missing = c1.assignments.create!(
  title: "Past Due Lab",
  points_possible: 25.0,
  submission_types: "online_upload",
  due_at: 2.days.ago.change(usec: 0),
  workflow_state: "published"
)
a_nodue = c1.assignments.create!(
  title: "Open Reading",
  points_possible: 10.0,
  submission_types: "online_text_entry",
  due_at: nil,
  workflow_state: "published"
)
a_submitted = c2.assignments.create!(
  title: "Submitted Homework",
  points_possible: 100.0,
  submission_types: "online_text_entry",
  due_at: 1.day.from_now.change(usec: 0),
  workflow_state: "published"
)
a_submitted.submit_homework(student, body: "Done!")

q1 = c1.quizzes.create!(
  title: "Chapter 1 Quiz",
  points_possible: 20.0,
  due_at: 3.days.from_now.change(usec: 0)
)
q1.publish!

d_graded = c1.discussion_topics.create!(
  title: "Graded Discussion",
  message: "Discuss topic 1",
  workflow_state: "active",
  assignment: c1.assignments.create!(
    title: "Graded Discussion",
    points_possible: 15.0,
    submission_types: "discussion_topic",
    due_at: 4.days.from_now.change(usec: 0),
    workflow_state: "published"
  )
)

# Announcements for GetUserAnnouncements
ann1 = c1.announcements.create!(title: "Welcome Announcement", message: "Welcome to CS101", user: teacher1)
ann2 = c2.announcements.create!(title: "Exam Schedule", message: "<p>Midterm next week</p>", user: teacher1)
ann1.update_or_create_participant(current_user: student)
p2 = ann2.update_or_create_participant(current_user: student)
p2.update!(workflow_state: "read")

puts JSON.pretty_generate(
  root_account_id: root.id,
  student_id: student.id,
  student_pseudonym_id: student_p.id,
  teacher1_id: teacher1.id,
  teacher1_pseudonym_id: teacher1_p.id,
  teacher2_id: teacher2.id,
  ta1_id: ta1.id,
  observer_id: observer.id,
  observer_pseudonym_id: observer_p.id,
  outsider_id: outsider.id,
  outsider_pseudonym_id: outsider_p.id,
  w_rails_id: w_rails_u.id,
  w_rails_pseudonym_id: w_rails_p.id,
  w_rust_id: w_rust_u.id,
  w_rust_pseudonym_id: w_rust_p.id,
  c1_id: c1.id,
  c2_id: c2.id,
  c_inv_id: c_inv.id,
  c_unpub_id: c_unpub.id,
  inv_id: inv.id,
  an_all_id: an_all.id,
  an_student_id: an_student.id,
  a_due_id: a_due.id,
  a_missing_id: a_missing.id,
  a_nodue_id: a_nodue.id,
  a_submitted_id: a_submitted.id,
  ann1_id: ann1.id,
  ann2_id: ann2.id,
  start_date: 7.days.ago.utc.iso8601,
  end_date: 14.days.from_now.utc.iso8601
)
