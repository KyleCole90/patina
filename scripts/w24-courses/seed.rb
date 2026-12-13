# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w24-courses gate 1. Prints one JSON line of ids.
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
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name, sis: nil)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(
    account: root,
    unique_id: "#{name.downcase.tr(" ", ".")}@example.com",
    sis_user_id: sis,
    password: "password123",
    password_confirmation: "password123"
  )
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One", sis: "sis_admin")
root.account_users.create!(user: admin)
site_adm, site_adm_p = make_user(root, "Site Admin", sis: "sis_site_admin")
Account.site_admin.account_users.create!(user: site_adm)
teacher, teacher_p = make_user(root, "Teacher One", sis: "sis_teacher")
student, student_p = make_user(root, "Student One", sis: "sis_student")
student.update!(time_zone: "America/Denver", pronouns: "they_them")
student2, student2_p = make_user(root, "Student Two", sis: "sis_student2")
limited, limited_p = make_user(root, "Limited Teacher", sis: "sis_limited")
outsider, outsider_p = make_user(root, "Out Sider", sis: "sis_outsider")

sub = root.sub_accounts.create!(name: "Sub")
course = sub.courses.create!(name: "Course One", workflow_state: "available")
section = course.default_section
section2 = course.course_sections.create!(name: "Second")
course.enroll_teacher(teacher, enrollment_state: "active", section:)
student_e = course.enroll_student(student, enrollment_state: "active", section:)
inactive_e = course.enroll_student(student2, enrollment_state: "inactive", section:)
lim_e = course.enroll_teacher(limited, enrollment_state: "active", section: section2, limit_privileges_to_course_section: true)
course.enroll_student(student2, enrollment_state: "active", section: section2)

# Course with offline web export enabled
root_exp = root
root_exp.settings = { enable_offline_web_export: { value: true, locked: false } }
root_exp.save!
exp_course = root.courses.create!(name: "Export Course", workflow_state: "available", settings: { enable_offline_web_export: true })
exp_course.enroll_teacher(teacher, enrollment_state: "active")
exp_course.enroll_student(student, enrollment_state: "active")

# Course with offline web export explicitly disabled
no_exp_course = root.courses.create!(name: "No Export", workflow_state: "available", settings: { enable_offline_web_export: false })
no_exp_course.enroll_teacher(teacher, enrollment_state: "active")
no_exp_course.enroll_student(student, enrollment_state: "active")

# Public course with lockable items
pub = root.courses.create!(name: "Public One", workflow_state: "available", is_public: true)
pub_asg = pub.assignments.create!(title: "Pub Asg", workflow_state: "published", unlock_at: Time.utc(2027, 6, 1, 12, 0, 0))
pub_quiz = pub.quizzes.create!(title: "Pub Quiz", workflow_state: "published", unlock_at: Time.utc(2027, 6, 1, 12, 0, 0))
pub_topic = pub.discussion_topics.create!(title: "Pub Topic", workflow_state: "active")

# Horizon test courses: compatible, classic-quiz, incompatible-entities
h_compat = root.courses.create!(name: "Horizon Compat", workflow_state: "available")
h_quiz = root.courses.create!(name: "Horizon Quiz", workflow_state: "available")
h_quiz.quizzes.create!(title: "Classic Q", workflow_state: "available")
h_incompat = root.courses.create!(name: "Horizon Incompat", workflow_state: "available")
h_incompat.discussion_topics.create!(title: "Disc 1", workflow_state: "active")
h_incompat.groups.create!(name: "Grp 1", workflow_state: "available")
h_incompat.assignments.create!(title: "Asg 1", workflow_state: "published", submission_types: "media_recording")

# Courses in different workflow states for event tests
c_created = root.courses.create!(name: "State Created", workflow_state: "created")
c_claimed = root.courses.create!(name: "State Claimed", workflow_state: "claimed")
c_completed = root.courses.create!(name: "State Completed", workflow_state: "completed")
c_deleted = root.courses.create!(name: "State Deleted", workflow_state: "deleted")
[c_claimed, c_completed, c_deleted].each do |cc|
  cc.enroll_teacher(teacher, enrollment_state: "active")
end


# Course under another root account, read by a custom account role with
# read_roster (integration/users_controller_spec "shows course user ...")
xroot = Account.create!(name: "Other Root")
xcourse = xroot.courses.create!(name: "X Course", workflow_state: "available")
xstudent, xstudent_p = make_user(xroot, "X Student")
xcourse.enroll_student(xstudent, enrollment_state: "active")
xrole = xroot.roles.create!(name: "custom", base_role_type: "AccountMembership")
RoleOverride.create!(context: xroot, permission: "read_roster", role: xrole, enabled: true)
rr_user, rr_user_p = make_user(root, "Roster Reader")
xroot.account_users.create!(user: rr_user, role: xrole)
xteacher, xteacher_p = make_user(root, "X Teacher")
xcourse.enroll_teacher(xteacher, enrollment_state: "active")

# 25 more terms: terms_api#index HTML paginates by 20
25.times { |i| root.enrollment_terms.create!(name: "Term #{i}", start_at: Time.utc(2020, 1, 1) + i.days) }

# A course with 23 prior users (concluded enrollments): prior_users pages by 20
prior = root.courses.create!(name: "Prior Course", workflow_state: "available")
prior.enroll_teacher(teacher, enrollment_state: "active")
23.times do |i|
  pu = User.create!(name: "Prior #{format("%02d", i)}", workflow_state: "registered")
  e = (i == 3) ? prior.enroll_teacher(pu, enrollment_state: "active") : prior.enroll_student(pu, enrollment_state: "active")
  e.complete!
end

# A pending invitation for student (enrollment_invitation)
inv_course = root.courses.create!(name: "Invite Course", workflow_state: "available")
inv_course.enroll_teacher(teacher, enrollment_state: "active")
inv_course.enroll_student(student, enrollment_state: "invited")

# A French course whose users show pronouns (courses#users translates them)
root.settings[:can_add_pronouns] = true
root.save!
fr_course = root.courses.create!(name: "Cours", workflow_state: "available", locale: "fr")
fr_course.enroll_teacher(teacher, enrollment_state: "active")
fr_course.enroll_student(student, enrollment_state: "active")
teacher.update!(pronouns: "she_her")
student2.update!(pronouns: "he_him")
fr_course.enroll_student(student2, enrollment_state: "active")

# A course whose stuck SIS fields are unsorted (reset_content rewrites them sorted)
stuck_course = root.courses.create!(name: "Stuck", workflow_state: "available")
stuck_course.update_columns(stuck_sis_fields: "start_at,name")
stuck_course.enroll_teacher(teacher, enrollment_state: "active")

# A self-enrollment course with a code (reset_content keeps it)
se_course = root.courses.create!(name: "Self Enroll", workflow_state: "available")
se_course.update_columns(self_enrollment: true, self_enrollment_code: "ABC123")
se_course.enroll_teacher(teacher, enrollment_state: "active")

# An empty section in a course with a gradebook filter (sections#destroy)
empty_sec = course.course_sections.create!(name: "Empty")
empty_sec2 = course.course_sections.create!(name: "Empty Two")
GradebookFilter.create!(course:, user: teacher, name: "Filter", payload: { conditions: [] })

# w24: locks ties, touch_on_unlock, statistics, module files, image
lk = root.courses.create!(name: "Locks", workflow_state: "available")
lk.enroll_teacher(teacher, enrollment_state: "active")
lk.enroll_student(student, enrollment_state: "active")
t0 = Time.utc(2026, 1, 2, 3, 4, 5)
lk_topics = 4.times.map { |i| lk.discussion_topics.create!(title: "T#{i}", workflow_state: "active") }
DiscussionTopic.where(id: lk_topics.map(&:id)).update_all(position: nil, created_at: t0)
lk_asgs = 4.times.map { |i| lk.assignments.create!(title: "A#{i}", workflow_state: "published") }
Assignment.where(id: lk_asgs.map(&:id)).update_all(created_at: t0)
soon = (Time.now.utc + 30.minutes).change(sec: 0)
lk_soon = lk.assignments.create!(title: "Soon", workflow_state: "published", unlock_at: soon)
lk_far = lk.assignments.create!(title: "Far", workflow_state: "published", unlock_at: Time.utc(2027, 1, 1))
lk_over = lk.assignments.create!(title: "Over", workflow_state: "published", unlock_at: Time.utc(2027, 1, 1))
ov = lk_over.assignment_overrides.create!(set_type: "ADHOC", unlock_at: soon, unlock_at_overridden: true)
ov.assignment_override_students.create!(user: student)

st = root.courses.create!(name: "Stats", workflow_state: "available")
st.enroll_teacher(teacher, enrollment_state: "active")
st.enroll_student(student, enrollment_state: "active")
sq = st.quizzes.create!(title: "SQ", workflow_state: "available")
sq.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "Q1", points_possible: 1 })
sq.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "Q2", points_possible: 1 })
sq.generate_quiz_data
sq.save!
sq.generate_submission(student)
st.quizzes.create!(title: "Empty", workflow_state: "available")
st_att = Attachment.create!(context: st, filename: "clip.mp4", uploaded_data: StringIO.new("x" * 2048), content_type: "video/mp4")
st_att.update_columns(media_entry_id: "m-1", content_type: "video/mp4")
st_img = Attachment.create!(context: st, filename: "pic.png", uploaded_data: StringIO.new("png" * 10), content_type: "image/png")
st_gone = Attachment.create!(context: st, filename: "gone.png", uploaded_data: StringIO.new("png"), content_type: "image/png")
st_gone.update_columns(file_state: "deleted")

md = root.courses.create!(name: "Mods", workflow_state: "available", default_view: "modules")
md.enroll_teacher(teacher, enrollment_state: "active")
md.enroll_student(student, enrollment_state: "active")
md_att = Attachment.create!(context: md, filename: "notes.txt", uploaded_data: StringIO.new("notes"), content_type: "text/plain")
mod = md.context_modules.create!(name: "M1")
mod.add_item(type: "attachment", id: md_att.id)
mod.add_item(type: "assignment", id: md.assignments.create!(title: "MA", workflow_state: "published").id)
mod2 = md.context_modules.create!(name: "M2", workflow_state: "unpublished")
mod2.add_item(type: "attachment", id: md_att.id)

st.update!(image_id: st_img.id.to_s)
bn = root.courses.create!(name: "Banner", workflow_state: "available")
bn.enroll_teacher(teacher, enrollment_state: "active")
bn.update!(banner_image_url: "https://example.org/b.png", image_url: "https://example.org/i.png")
tcs = [nil, [], [{ id: 0 }], [{ "id" => 1, "hidden" => true }], [{ id: 2, hidden: true, position: 1 }],
       [{ "id" => 3 }.with_indifferent_access, { "id" => "context_external_tool_5" }], [1], [nil, { "id" => 0 }]].map do |tc|
  c = root.courses.create!(name: "Tabs", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.update_columns(tab_configuration: tc)
  c.id
end
hd = root.courses.create!(name: "Hash Tabs", workflow_state: "available")
hd.enroll_teacher(teacher, enrollment_state: "active")
Course.where(id: hd.id).update_all(tab_configuration: { a: 1 }.to_yaml)
tcs << hd.id
pc = root.courses.create!(name: "Paces", workflow_state: "available")
pc.enroll_teacher(teacher, enrollment_state: "active")
pc.update!(enable_course_paces: true)

pc.course_paces.create!(workflow_state: "active")
pc.course_paces.create!(workflow_state: "deleted")
wk = root.courses.create!(name: "Wiki Roles", workflow_state: "available")
wk.enroll_teacher(teacher, enrollment_state: "active")
wk.wiki_pages.create!(title: "P1", editing_roles: "teachers")
wk2 = root.courses.create!(name: "Wiki Other", workflow_state: "available")
wk2.enroll_teacher(teacher, enrollment_state: "active")
wk2.wiki_pages.create!(title: "P2", editing_roles: "teachers,students")
hr = root.courses.create!(name: "Homeroom", workflow_state: "available")
hr.update!(homeroom_course: true)
hr.enroll_teacher(teacher, enrollment_state: "active")

puts({
  wk: wk.id, wk2: wk2.id, hr: hr.id,
  bn: bn.id, tcs: tcs, pc: pc.id,
  lk: lk.id, lk_topics: lk_topics.map(&:id), lk_asgs: lk_asgs.map(&:id), lk_soon: lk_soon.id, lk_far: lk_far.id, lk_over: lk_over.id,
  st: st.id, sq: sq.id, st_img: st_img.id, st_gone: st_gone.id, st_att: st_att.id, md: md.id, md_att: md_att.id,
  empty_sec: empty_sec.id, empty_sec2: empty_sec2.id,
  se_course: se_course.id,
  stuck_course: stuck_course.id,
  fr_course: fr_course.id,
  inv_course: inv_course.id,
  prior: prior.id,
  xroot: xroot.id, xcourse: xcourse.id, xstudent: xstudent.id, rr_user: rr_user.id, xteacher: xteacher.id,
  xstudent_p: xstudent_p.id, rr_user_p: rr_user_p.id, xteacher_p: xteacher_p.id,
  root: root.id, sub: sub.id, course: course.id,
  section: section.id, section2: section2.id, student_e: student_e.id, inactive_e: inactive_e.id, lim_e: lim_e.id,
  exp_course: exp_course.id, no_exp_course: no_exp_course.id,
  pub: pub.id, pub_asg: pub_asg.id, pub_quiz: pub_quiz.id, pub_topic: pub_topic.id,
  h_compat: h_compat.id, h_quiz: h_quiz.id, h_incompat: h_incompat.id,
  c_created: c_created.id, c_claimed: c_claimed.id, c_completed: c_completed.id, c_deleted: c_deleted.id,
  admin: admin.id, site_adm: site_adm.id, teacher: teacher.id, student: student.id, student2: student2.id, limited: limited.id, outsider: outsider.id,
  admin_p: admin_p.id, site_adm_p: site_adm_p.id, teacher_p: teacher_p.id, student_p: student_p.id, student2_p: student2_p.id, limited_p: limited_p.id, outsider_p: outsider_p.id,
}.to_json)
