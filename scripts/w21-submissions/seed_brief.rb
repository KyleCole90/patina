# frozen_string_literal: true

# Seeds fixtures for wave 21 brief items:
# - gradebooks#grade_summary anonymous comment authors, course nicknames, HTML placeholders
# - eportfolios#export + submissions#index?zip=1 (ContentZipper sender)
# - speed_grader assignment overrides
# - submission_comment missing submission_id (orphan comments, draft/published)
# - Turnitin / VeriCite shapes (show)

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

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

now = Time.zone.parse("2026-05-04 12:00:00 UTC")

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
ta_lim, ta_lim_p = make_user(root, "Ta Limited")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
obs, obs_p = make_user(root, "Observer One")

course = root.courses.create!(name: "Brief Course", course_code: "BC101", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Section 1")
sec2 = course.course_sections.create!(name: "Section 2")

course.enroll_teacher(teacher, enrollment_state: "active", course_section: sec1)
e_ta = course.enroll_ta(ta_lim, enrollment_state: "active", course_section: sec1)
e_ta.update!(limit_privileges_to_course_section: true)
course.enroll_student(s1, enrollment_state: "active", course_section: sec1)
course.enroll_student(s2, enrollment_state: "active", course_section: sec2)
e_obs = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", course_section: sec1)
e_obs.update!(associated_user_id: s1.id)

# Course nickname for s1
s1.set_preference(:course_nicknames, course.id, "My Nickname Course")
s1.save!

# 1. Anonymous comment authors in grade_summary
a_anon_unposted = course.assignments.create!(
  title: "Anon Unposted",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  anonymous_grading: true
)
sub_au = a_anon_unposted.find_or_create_submission(s1)
sub_au.update!(workflow_state: "submitted", submission_type: "online_text_entry", body: "hi", submitted_at: now - 1.hour)
sub_au.submission_comments.create!(author: s1, comment: "student own comment on unposted anon")
sub_au.submission_comments.create!(author: teacher, comment: "teacher comment on unposted anon")
sub_au.submission_comments.create!(author: s2, comment: "peer comment on unposted anon", anonymous: false)
sub_au.submission_comments.create!(author: s2, comment: "peer anon comment", anonymous: true)

a_anon_posted = course.assignments.create!(
  title: "Anon Posted",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  anonymous_grading: true
)
sub_ap = a_anon_posted.find_or_create_submission(s1)
sub_ap.update!(workflow_state: "graded", score: 9, grade: "9", grader: teacher, posted_at: now, graded_at: now)
sub_ap2 = a_anon_posted.find_or_create_submission(s2)
sub_ap2.update!(workflow_state: "graded", score: 8, grade: "8", grader: teacher, posted_at: now, graded_at: now)
sub_ap.submission_comments.create!(author: s1, comment: "student comment posted anon")
sub_ap.submission_comments.create!(author: s2, comment: "peer comment posted anon", anonymous: false)

a_anon_pr = course.assignments.create!(
  title: "Anon Peer Review",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  peer_reviews: true,
  anonymous_peer_reviews: true
)
sub_apr = a_anon_pr.find_or_create_submission(s1)
sub_apr.update!(workflow_state: "graded", score: 10, grade: "10", grader: teacher, posted_at: now, graded_at: now)
sub_apr.submission_comments.create!(author: s2, comment: "anon peer review comment")
sub_apr.submission_comments.create!(author: teacher, comment: "teacher comment on anon pr")

# 2. SpeedGrader overrides assignments
a_ov_adhoc = course.assignments.create!(
  title: "Ov ADHOC",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  due_at: now + 1.day
)
ov_a = a_ov_adhoc.assignment_overrides.create!(set_type: "ADHOC", title: "1 student", due_at: now + 2.days, due_at_overridden: true)
ov_a.assignment_override_students.create!(user: s1)

a_ov_only_one = course.assignments.create!(
  title: "Ov Only One",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  only_visible_to_overrides: true
)
a_ov_only_one.assignment_overrides.create!(set: sec1, due_at: now + 3.days, due_at_overridden: true)

a_ov_only_nil = course.assignments.create!(
  title: "Ov Only Nil",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  only_visible_to_overrides: true
)
a_ov_only_nil.assignment_overrides.create!(set: sec1, due_at: nil, due_at_overridden: true)

a_ov_sec_two = course.assignments.create!(
  title: "Ov Two Sections",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  only_visible_to_overrides: true
)
a_ov_sec_two.assignment_overrides.create!(set: sec1, due_at: now + 2.days, due_at_overridden: true)
a_ov_sec_two.assignment_overrides.create!(set: sec2, due_at: now + 4.days, due_at_overridden: true)

# 3. Orphan submission_comments (submission_id = NULL)
c_orphan_draft = sub_au.submission_comments.create!(author: teacher, comment: "orphan draft", draft: true)
c_orphan_draft.update_column(:submission_id, nil)
c_orphan_pub = sub_au.submission_comments.create!(author: teacher, comment: "orphan pub", draft: false)
c_orphan_pub.update_column(:submission_id, nil)

# 4. Eportfolio for zip export
ep = s1.eportfolios.create!(name: "My Portfolio")
cat = ep.eportfolio_categories.create!(name: "Home")
ep.eportfolio_entries.create!(name: "Welcome", eportfolio_category: cat, content: [{ section_type: "rich_text", content: "Hello" }])

# 5. Assignment with upload for submissions#index?zip=1
a_zip = course.assignments.create!(
  title: "Zip HW",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_upload"
)
sub_zip = a_zip.find_or_create_submission(s2)
att_zip = Attachment.create!(
  context: s2,
  user: s2,
  display_name: "hw.txt",
  filename: "hw.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("hello world")
)
sub_zip.update!(workflow_state: "submitted", submission_type: "online_upload", attachment_ids: att_zip.id.to_s, submitted_at: now)

# 6. Turnitin / VeriCite submissions (in a separate course so course 1 exercises grade_summary without plagiarism tools)
course_plag = root.courses.create!(name: "Plagiarism Course", course_code: "PC101", workflow_state: "available")
course_plag.enroll_teacher(teacher, enrollment_state: "active")
course_plag.enroll_student(s2, enrollment_state: "active")

a_tii = course_plag.assignments.create!(
  title: "Turnitin HW",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  turnitin_enabled: true,
  turnitin_settings: { originality_report_visibility: "after_grading" },
  due_at: now - 1.day
)
sub_tii = a_tii.find_or_create_submission(s2)
sub_tii.update!(
  workflow_state: "graded",
  submission_type: "online_text_entry",
  body: "essay",
  score: 8,
  grade: "8",
  grader: teacher,
  posted_at: now,
  graded_at: now,
  turnitin_data: { "submission_#{sub_tii.id}" => { similarity_score: 25, state: "acceptable" } }
)

a_vc = course_plag.assignments.create!(
  title: "VeriCite HW",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  vericite_enabled: true,
  turnitin_settings: { originality_report_visibility: "after_due_date" },
  due_at: now - 1.day
)
sub_vc = a_vc.find_or_create_submission(s2)
sub_vc.update!(
  workflow_state: "graded",
  submission_type: "online_text_entry",
  body: "essay vc",
  score: 9,
  grade: "9",
  grader: teacher,
  posted_at: now,
  graded_at: now,
  turnitin_data: { provider: :vericite, "submission_#{sub_vc.id}" => { similarity_score: 12, state: "acceptable" } }
)

puts({
  root: root.id, site_admin: site_admin.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, ta_lim_p: ta_lim_p.id, s1_p: s1_p.id, s2_p: s2_p.id, obs_p: obs_p.id,
  admin: admin.id, teacher: teacher.id, ta_lim: ta_lim.id, s1: s1.id, s2: s2.id, obs: obs.id,
  course: course.id,
  course_plag: course_plag.id,
  a_anon_unposted: a_anon_unposted.id,
  a_anon_posted: a_anon_posted.id,
  a_anon_pr: a_anon_pr.id,
  a_ov_adhoc: a_ov_adhoc.id,
  a_ov_only_one: a_ov_only_one.id,
  a_ov_only_nil: a_ov_only_nil.id,
  a_ov_sec_two: a_ov_sec_two.id,
  c_orphan_draft: c_orphan_draft.id,
  c_orphan_pub: c_orphan_pub.id,
  ep: ep.id,
  a_zip: a_zip.id,
  a_tii: a_tii.id,
  a_vc: a_vc.id
}.to_json)
