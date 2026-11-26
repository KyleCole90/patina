# Seeds a test world on a slot's database for page-shell Gate 1 HTTP parity.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
root.enable_feature!(:a11y_checker_ga1)
root.enable_canvas_authentication
root.settings[:open_registration] = true
root.settings[:enable_profiles] = true
# help link: a custom name that needs escaping and a non-default icon
root.settings[:help_link_name] = %(Get <Help> & "more" / 'now')
root.settings[:help_link_icon] = "cog"
root.save!

sub1 = root.sub_accounts.create!(name: "College of Science")
sub2 = sub1.sub_accounts.create!(name: "Department of Physics")
sub3 = sub2.sub_accounts.create!(name: "Astrophysics Lab")
sub4 = sub3.sub_accounts.create!(name: "Deep Space Group")

spring = root.enrollment_terms.create!(name: "Spring 2026")

course_default = Course.create!(account: root, name: "Parity 101", course_code: "P101", workflow_state: "available")
course_default.wiki_pages.create!(title: "Welcome", workflow_state: "active")
course_term = Course.create!(account: root, enrollment_term: spring, name: "Term Course", course_code: "T202", workflow_state: "available")
course_sub = Course.create!(account: sub1, name: "Sub Course", course_code: "S303", workflow_state: "available")
course_sub.wiki_pages.create!(title: "Welcome", workflow_state: "active")
course_lti = Course.create!(account: root, name: "LTI Course", course_code: "L404", workflow_state: "available")

def make_user(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  u
end

teacher = make_user("teacher")
course_deleted = Course.create!(account: root, name: "Gone 505", course_code: "G505", workflow_state: "available")
[course_default, course_term, course_sub, course_lti, course_deleted].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
end

admin = make_user("admin")
root.account_users.create!(user: admin)

sub_admin = make_user("sub_admin")
sub1.account_users.create!(user: sub_admin)

student_badges = make_user("student_badges")
course_default.enroll_student(student_badges, enrollment_state: "active")
# Assignment 1: graded & auto-posted -> unread (+1)
a1 = course_default.assignments.create!(title: "A1", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
a1.grade_student(student_badges, grade: "9", grader: teacher)
# Assignment 2: graded & auto-posted, marked read -> (+0)
a2 = course_default.assignments.create!(title: "A2", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
s2 = a2.grade_student(student_badges, grade: "10", grader: teacher).first
ContentParticipation.participate(content: s2, user: student_badges, workflow_state: "read", content_item: "grade")
# Assignment 3: ungraded with teacher comment -> unread (+1)
a3 = course_default.assignments.create!(title: "A3", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
s3 = a3.submission_for_student(student_badges)
s3.add_comment(author: teacher, comment: "Nice start")
# Assignment 4: manually posted & unposted -> (+0)
a4 = course_default.assignments.create!(title: "A4", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
a4.post_policy.update!(post_manually: true)
a4.grade_student(student_badges, grade: "8", grader: teacher)
# Clear ContentParticipationCount so first-visit calculation runs fresh
ContentParticipationCount.where(user_id: student_badges.id).delete_all

student_groups = make_user("student_groups")
course_default.enroll_student(student_groups, enrollment_state: "active")
grp = course_default.groups.create!(name: "Study Group")
grp.add_user(student_groups)
student_groups.preferences[:files_ui_version] = "v2"
student_groups.save!
student_groups.set_preference(:selected_calendar_contexts, ["course_#{course_default.id}"])

student_collapsed = make_user("student_collapsed")
course_default.enroll_student(student_collapsed, enrollment_state: "active")
student_collapsed.preferences[:collapse_global_nav] = true
student_collapsed.preferences[:collapse_course_nav] = true
student_collapsed.save!

student_sub = make_user("student_sub")
course_sub.enroll_student(student_sub, enrollment_state: "active")

# Tools on course_lti: Quizzes 2 (tool_id, no placements) + post_grades placement
course_lti.context_external_tools.create!(
  name: "Quizzes.Next", consumer_key: "k1", shared_secret: "s1",
  tool_id: "Quizzes 2", url: "http://example.com/q2"
)
course_lti.context_external_tools.create!(
  name: "SIS Sync", consumer_key: "k2", shared_secret: "s2",
  url: "http://example.com/sis",
  settings: { post_grades: { url: "http://example.com/sis/post" } }
)

fake_student = course_default.student_view_student

course_deleted.destroy
other_root = Account.create!(name: "Other Root")
course_other = Course.create!(account: other_root, name: "Other 606", course_code: "O606", workflow_state: "available")
course_other.wiki_pages.create!(title: "Page1", workflow_state: "active")
course_other.enroll_teacher(teacher, enrollment_state: "active")
course_other.enroll_student(student_groups, enrollment_state: "active")

admin_token = admin.access_tokens.create!(purpose: "parity").full_token
student_token = student_groups.access_tokens.create!(purpose: "parity").full_token

User.where.not(id: nil).find_each { |u| u.update!(features_used: "cc_prefs") }

puts JSON.generate(
  root: root.id,
  sub1: sub1.id,
  sub2: sub2.id,
  sub3: sub3.id,
  sub4: sub4.id,
  course_default: course_default.id,
  course_term: course_term.id,
  course_sub: course_sub.id,
  course_lti: course_lti.id,
  course_deleted: course_deleted.id,
  course_other: course_other.id,
  teacher_p: teacher.pseudonym.id,
  admin_p: admin.pseudonym.id,
  sub_admin_p: sub_admin.pseudonym.id,
  student_badges_p: student_badges.pseudonym.id,
  student_badges_id: student_badges.id,
  student_groups_p: student_groups.pseudonym.id,
  student_groups_id: student_groups.id,
  student_collapsed_p: student_collapsed.pseudonym.id,
  student_sub_p: student_sub.pseudonym.id,
  teacher_id: teacher.id,
  fake_student_id: fake_student.id,
  admin_token: admin_token,
  student_token: student_token
)
