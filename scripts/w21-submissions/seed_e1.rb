# frozen_string_literal: true

# Seeds fixtures for Wave E1 Gate 1 checks:
# - audit_events non-json Accept
# - read_state / mark_read / mark_submission_item_read / clear_unread missing rows
# - peer_reviews#allocate (GMT lock, missing assessor sub, pr_sub not started/locked) + destroy completed pr_sub
# - files/pending (comment, message, group submit, attach_discussion_file on group, non-assignment asset_string)
# - late_policy create/update triggering LatePolicyApplicator on published course with late & missing subs
# - submissions#create web validation redirects (locked, blank text, unpublished, disallowed type, missing media/annotatable)

require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name, tz: nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher E1")
s1, s1_p = make_user(root, "Student E1")
s2, s2_p = make_user(root, "Student E2", tz: "GMT")

course = root.courses.create!(name: "Wave E1 Course", course_code: "WE1", workflow_state: "available")
course.enable_feature!(:peer_review_allocation_and_grading)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

# Normal published assignment (s1 has submission; s2 has NO submission row)
asg = course.assignments.create!(
  title: "HW E1",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry,online_upload",
  due_at: 2.days.ago
)
sub_s1 = asg.find_or_create_submission(s1)
# Make s1 late with a score so LatePolicyApplicator recalculates it
sub_s1.update!(
  submission_type: "online_text_entry",
  body: "hello",
  workflow_state: "graded",
  submitted_at: 1.day.ago,
  score: 10.0,
  grade: "10",
  graded_at: 1.hour.ago,
  grader: teacher,
  cached_due_date: 2.days.ago
)
# Delete s2's auto-created submission so s2 truly has no row
asg.submissions.where(user_id: s2.id).delete_all
ContentParticipationCount.delete_all

# Missing submission assignment for LatePolicyApplicator missing deduction
asg_miss = course.assignments.create!(
  title: "Missing HW",
  points_possible: 20,
  workflow_state: "published",
  submission_types: "online_text_entry",
  due_at: 3.days.ago
)
sub_miss = asg_miss.find_or_create_submission(s1)
sub_miss.update!(cached_due_date: 3.days.ago)

# Locked assignment for submissions#create + peer_reviews#allocate GMT lock
asg_locked = course.assignments.create!(
  title: "Locked HW",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  unlock_at: 3.days.from_now,
  peer_reviews: true,
  peer_review_count: 1,
  peer_review_submission_required: false
)

# Peer review assignment where s2 has NO submission row (for missing assessor sub)
asg_pr_nosub = course.assignments.create!(
  title: "PR NoSub",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  peer_reviews: true,
  peer_review_count: 1,
  peer_review_submission_required: false
)
asg_pr_nosub.submissions.where(user_id: s2.id).delete_all

# Unpublished assignment for submissions#create web redirect
asg_unpub = course.assignments.create!(
  title: "Unpub HW",
  points_possible: 10,
  workflow_state: "unpublished",
  submission_types: "online_text_entry"
)

# Media + annotation assignment for submissions#create web redirects
asg_media = course.assignments.create!(
  title: "Media HW",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "media_recording,student_annotation"
)

# Group + group assignment for files/pending
gc = course.group_categories.create!(name: "E1 Groups")
grp = gc.groups.create!(name: "Group Alpha", context: course, workflow_state: "available")
grp.add_user(s1)
asg_grp = course.assignments.create!(
  title: "Group Upload",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_upload",
  group_category: gc
)

def tok(u, p)
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w21-e1")
  { token: t.full_token, user_id: u.id, login: p.unique_id }
end

puts JSON.generate({
  root: root.id,
  course: course.id,
  asg: asg.id,
  sub_s1: sub_s1.id,
  asg_miss: asg_miss.id,
  asg_locked: asg_locked.id,
  asg_pr_nosub: asg_pr_nosub.id,
  asg_unpub: asg_unpub.id,
  asg_media: asg_media.id,
  asg_grp: asg_grp.id,
  grp: grp.id,
  admin: admin.id,
  admin_p: admin_p.id,
  teacher: teacher.id,
  teacher_p: teacher_p.id,
  s1: s1.id,
  s1_p: s1_p.id,
  s2: s2.id,
  s2_p: s2_p.id,
  users: {
    admin: tok(admin, admin_p),
    teacher: tok(teacher, teacher_p),
    s1: tok(s1, s1_p),
    s2: tok(s2, s2_p),
  }
})
