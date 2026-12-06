# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for routes-files-users-courses Gate 1.
# Prints one JSON line with IDs, UUIDs, codes, and JWTs.
require "json"
require "stringio"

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
root.enable_feature!(:discussion_summary)
root.enable_feature!(:discussion_insights)
root.enable_feature!(:a11y_checker_ga1)
site_admin.enable_feature!(:disallow_threaded_replies_fix_alert)
site_admin.enable_feature!(:disallow_threaded_replies_manage)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, state: "registered")
  u = User.create!(name:, workflow_state: state)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active") unless state == "creation_pending"
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")
unreg, unreg_p = make_user(root, "Unreg User", state: "creation_pending")

# Mobile access token for s1
mob_dev_key = DeveloperKey.create!(name: "Mobile App", account: root, workflow_state: "active", is_lti_key: false)
mob_token = s1.access_tokens.create!(developer_key: mob_dev_key, purpose: "candroid")

course = root.courses.create!(name: "Course One", workflow_state: "available", self_enrollment: true, self_enrollment_code: "SELF42")
course.enroll_teacher(teacher, enrollment_state: "active")
e_s1 = course.enroll_student(s1, enrollment_state: "active")
e_s1.update!(self_enrolled: true)
e_s2 = course.enroll_student(s2, enrollment_state: "active")

# Quiz migration alert for teacher
qma = QuizMigrationAlert.create!(course:, user: teacher, migration_type: "ContentMigration", migration_id: 1)

# Groups
cat = course.group_categories.create!(name: "Projects")
group = course.groups.create!(name: "Team A", group_category: cat)
group.add_user(s1, "accepted")
acct_group = root.groups.create!(name: "Account Club")
acct_group.add_user(s1, "accepted")

# Discussion topics + summary + insight + insight entry
topic = course.discussion_topics.create!(
  title: "Side Topic One",
  message: "<p>Hello <img src='x.png'></p>",
  user: teacher,
  discussion_type: "side_comment",
  summary_enabled: true
)
topic2 = course.discussion_topics.create!(
  title: "Side Topic Two",
  message: "<p>Plain text</p>",
  user: teacher,
  discussion_type: "side_comment"
)
topic_ann = course.announcements.create!(title: "Course Ann", message: "<p>Hi</p>", user: teacher)

grp_topic = group.discussion_topics.create!(
  title: "Group Topic",
  message: "<p>Group msg</p>",
  user: s1,
  summary_enabled: true
)
acct_grp_topic = acct_group.discussion_topics.create!(
  title: "Account Group Topic",
  message: "<p>Acct group msg</p>",
  user: s1
)

entry = topic.discussion_entries.create!(user: s1, message: "Student reply")
entry_ver = DiscussionEntryVersion.where(discussion_entry_id: entry.id).last ||
            DiscussionEntryVersion.create!(discussion_entry: entry, root_account: root, message: entry.message, user: s1)
summary = DiscussionTopicSummary.create!(
  discussion_topic: topic,
  user: teacher,
  root_account: root,
  llm_config_version: "refined-V2_A",
  dynamic_content_hash: "a" * 64,
  summary: "A short summary."
)
grp_summary = DiscussionTopicSummary.create!(
  discussion_topic: grp_topic,
  user: teacher,
  root_account: root,
  llm_config_version: "refined-V2_A",
  dynamic_content_hash: "b" * 64,
  summary: "Group summary."
)
insight = DiscussionTopicInsight.create!(discussion_topic: topic, user: teacher, root_account: root, workflow_state: "completed")
insight_entry = topic.insight_entries.create!(
  discussion_topic_insight: insight,
  discussion_entry: entry,
  discussion_entry_version: entry_ver,
  root_account: root,
  locale: "en",
  dynamic_content_hash: "short",
  ai_evaluation: { "final_label" => "relevant", "feedback" => "good" }
)

# Files in Course, Group, Account, User (with locked & hidden files for security checks)
def make_att(context, folder, filename, body, locked: false, hidden: false)
  att = context.attachments.new(
    filename:,
    display_name: filename,
    content_type: "text/plain",
    folder:,
    uploaded_data: StringIO.new(body)
  )
  att.locked = locked
  att.hidden = hidden
  att.save!
  att
end

c_root = Folder.root_folders(course).first
c_sub = c_root.sub_folders.create!(name: "sub", context: course)
c_file = make_att(course, c_root, "hello.txt", "hello course file")
c_sub_file = make_att(course, c_sub, "nested.txt", "nested course file")
c_locked = make_att(course, c_root, "locked.txt", "secret locked", locked: true)
c_hidden = make_att(course, c_root, "hidden.txt", "secret hidden", hidden: true)

g_root = Folder.root_folders(group).first
g_file = make_att(group, g_root, "grp.txt", "hello group file")
g_locked = make_att(group, g_root, "glocked.txt", "secret group", locked: true)

a_root = Folder.root_folders(root).first
a_file = make_att(root, a_root, "acct.txt", "hello account file")

u_root = Folder.root_folders(s1).first
u_file = make_att(s1, u_root, "mine.txt", "s1 private file")

att_jwt = CanvasSecurity.create_jwt(id: c_file.id)


# fuc-tail: a site admin, users#destroy targets, youtube flag
sa_user, sa_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: sa_user)
lonely, lonely_p = make_user(root, "Lonely User")
lonely_admin, lonely_admin_p = make_user(root, "Lonely Admin")
root.account_users.create!(user: lonely_admin)
course.enable_feature!(:youtube_migration)
c_sub_file2 = make_att(course, c_sub, "another.txt", "second nested")
grp_entry = grp_topic.discussion_entries.create!(user: s1, message: "Group reply")

# fuc-tail2: a second course s1 and teacher share, with an ungraded submission
course2 = root.courses.create!(name: "Course Two", workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
course2.enroll_student(s1, enrollment_state: "active")
asg2 = course2.assignments.create!(title: "Essay Two", submission_types: "online_text_entry", points_possible: 10)
asg2.submit_homework(s1, body: "my essay")
asg_lock = course.assignments.create!(title: "Locked Later", unlock_at: Time.utc(2030, 1, 1), lock_at: Time.utc(2030, 2, 1), workflow_state: "published")
asg_open = course.assignments.create!(title: "Open Now", workflow_state: "published")
asg_open.update_column(:created_at, asg_lock.created_at + 1)

# fuc-tail3: the manually-created courses account exists, a template course
mcc = root.manually_created_courses_account
course3 = root.courses.create!(name: "Course Three", workflow_state: "created")
course3.enroll_teacher(teacher, enrollment_state: "active")

# write-safety: quiz and topic locks for courses#locks
q_future = course.quizzes.create!(title: "Q Future", quiz_type: "survey", unlock_at: Time.utc(2030, 1, 1))
q_past = course.quizzes.create!(title: "Q Past", quiz_type: "survey", lock_at: Time.utc(2020, 1, 1))
q_open = course.quizzes.create!(title: "Q Open", quiz_type: "survey")
q_graded = course.quizzes.create!(title: "Q Graded", quiz_type: "assignment")
q_graded.publish!
q_mod = course.quizzes.create!(title: "Q Module", quiz_type: "survey")
course.context_modules.create!(name: "Lock Module").add_item(type: "quiz", id: q_mod.id)
t_delayed = course.discussion_topics.create!(title: "Delayed", message: "x", user: teacher, delayed_post_at: Time.utc(2030, 1, 1))
t_locked = course.discussion_topics.create!(title: "Locked", message: "x", user: teacher)
t_locked.lock!

# write-safety: pseudonyms#change_password nonces
s2_cc = s2.communication_channels.first
s2_cc.set_confirmation_code(reset: true)
s2_cc.save!
pre, pre_p = make_user(root, "Pre User", state: "pre_registered")
pre_cc = pre.communication_channels.first
pre_cc.update_columns(workflow_state: "unconfirmed")
pre_cc.set_confirmation_code(reset: true)
pre_cc.save!
old_cc = outsider.communication_channels.first
old_cc.set_confirmation_code(reset: true)
old_cc.save!
old_cc.update_columns(confirmation_code_expires_at: Time.utc(2020, 1, 1))

# groups-a: a conferencing plugin, so `require_config` passes
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.example.com", secret: "secret", recording_enabled: true })
conf = course.web_conferences.create!(title: "Course Conf", conference_type: "BigBlueButton", user: teacher)
conf.add_initiator(teacher)
gconf = group.web_conferences.create!(title: "Group Conf", conference_type: "BigBlueButton", user: s1)
gconf.add_initiator(s1)
# shared-errors: a Google Docs collaboration and the category id
PluginSetting.create!(name: "google_drive", settings: {})
collab = course.collaborations.create!(title: "Doc", user: teacher, collaboration_type: "GoogleDocs")
collab.update_columns(type: "GoogleDocsCollaboration")

# errors2: module items for item_redirect (a plain page and a gated one)
EXTRA = {}
m_plain = course.context_modules.create!(name: "Plain Module")
plain_page = course.wiki_pages.create!(title: "Plain Page", body: "hi")
t_plain = m_plain.add_item(type: "wiki_page", id: plain_page.id)
t_plain_asg = m_plain.add_item(type: "assignment", id: asg_open.id)
m_gated = course.context_modules.create!(name: "Gated Module")
gated_page = course.wiki_pages.create!(title: "Gated Page", body: "hi")
t_gated = m_gated.add_item(type: "wiki_page", id: gated_page.id)
m_gated.update!(completion_requirements: [{ id: t_gated.id, type: "must_view" }])
t_quiz = m_plain.add_item(type: "quiz", id: q_open.id)
EXTRA.merge!(m_plain: m_plain.id, t_plain: t_plain.id, t_plain_asg: t_plain_asg.id, m_gated: m_gated.id, t_gated: t_gated.id, t_quiz: t_quiz.id)
# a user with no pseudonym, reached through an access token
nopseudo = User.create!(name: "No Pseudo", workflow_state: "registered")
course.enroll_student(nopseudo, enrollment_state: "active")
np_token = nopseudo.access_tokens.create!(purpose: "errors2")
EXTRA.merge!(nopseudo_id: nopseudo.id, np_token: np_token.full_token)
# a session-less bearer token for s1 (web routes must ignore it)
EXTRA.merge!(s1_tok: s1.access_tokens.create!(purpose: "w18 web").full_token)
# outcomes, rubrics and eportfolios for the 404 / login cases
outcome = course.created_learning_outcomes.create!(title: "Outcome", short_description: "o")
og = course.root_outcome_group.child_outcome_groups.create!(title: "Group", context: course)
rubric = course.rubrics.create!(title: "Rubric", user: teacher, data: [{ points: 5, description: "c", id: "c1", ratings: [{ points: 5, description: "f", id: "r1" }] }])
rassoc = rubric.associate_with(asg_open, course, purpose: "grading")
ep = s1.eportfolios.create!(name: "Folio")
ep_cat = ep.eportfolio_categories.create!(name: "Cat")
ep_entry = ep.eportfolio_entries.create!(name: "Entry", eportfolio_category: ep_cat)
EXTRA.merge!(outcome: outcome.id, og: og.id, rubric: rubric.id, rassoc: rassoc.id, ep: ep.id, ep_cat: ep_cat.id, ep_entry: ep_entry.id)
# pilot-format: rows for the format-suffix routes
section = course.course_sections.create!(name: "Section B")
qb = course.assessment_question_banks.create!(title: "Bank C")
aqb = root.assessment_question_banks.create!(title: "Bank A")
gs = course.grading_standards.create!(title: "Std", data: { "A" => 0.9, "F" => 0.0 })
arub = root.rubrics.create!(title: "Acct Rubric", user: admin, data: [{ points: 5, description: "c", id: "c1", ratings: [{ points: 5, description: "f", id: "r1" }] }])
gpage = group.wiki_pages.create!(title: "Group Page", body: "hi")
EXTRA.merge!(section: section.id, qb: qb.id, aqb: aqb.id, gs: gs.id, arub: arub.id, gpage: gpage.url)
# params-pages: gradebook, grading periods, terms, notifications
gps = GradingPeriodGroup.create!(title: "GP Set", root_account: root)
gps.enrollment_terms << root.default_enrollment_term
gp = gps.grading_periods.create!(title: "GP1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 12, 31))
col = course.custom_gradebook_columns.create!(title: "Notes")
gfilter = course.gradebook_filters.create!(user: teacher, name: "F1", payload: { "a" => 1 })
lp = LatePolicy.create!(course:, late_submission_deduction: 10)
course2_lp_free = course2
term = root.enrollment_terms.create!(name: "Term X")
note = root.announcements.create!(subject: "Note", message: "hi", user: admin, start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2027, 1, 1))
dk = DeveloperKey.create!(name: "Key", account: root, workflow_state: "active", is_lti_key: true, public_jwk: { "kty" => "RSA", "e" => "AQAB", "n" => "abc", "kid" => "k1", "alg" => "RS256", "use" => "sig" })
course.enable_feature!(:final_grades_override)
course.allow_final_grade_override = "true"
course.enable_feature!(:outcome_gradebook)
course.enable_course_paces = true
course.save!
csp_sub = root.sub_accounts.create!(name: "CSP Sub")
csp_sub.enable_csp!
EXTRA.merge!(csp_sub: csp_sub.id)
# feeds: an enrollment in an unpublished course, a membership in a deleted group
e_c3 = course3.enrollments.where(user_id: teacher.id).first
dead_group = course.groups.create!(name: "Dead Team", group_category: cat)
dead_gm = dead_group.add_user(s2, "accepted")
dead_group.update_column(:workflow_state, "deleted")
s1_gm = group.group_memberships.where(user_id: s1.id).first
EXTRA.merge!(e_c3_uuid: e_c3.uuid, dead_gm_uuid: dead_gm.uuid, s1_gm_uuid: s1_gm.uuid, group_uuid: group.uuid, s1_uuid: s1.uuid)

EXTRA.merge!(gps: gps.id, gp: gp.id, col: col.id, gfilter: gfilter.id, lp: lp.id, term: term.id, note: note.id, dk: dk.id)
puts({ **EXTRA, conf: conf.id, gconf: gconf.id, cat: cat.id, collab: collab.id,
  s2_nonce: s2_cc.confirmation_code, pre_p: pre_p.id, pre_nonce: pre_cc.confirmation_code,
  old_nonce: old_cc.confirmation_code,
  q_future: q_future.id, q_past: q_past.id, q_open: q_open.id, q_graded: q_graded.id, q_mod: q_mod.id,
  t_delayed: t_delayed.id, t_locked: t_locked.id,
  mcc: mcc.id, course3: course3.id,
  c_root: c_root.id, c_sub: c_sub.id, c_sub_file2: c_sub_file2.id, g_root: g_root.id, u_root: u_root.id,
  entry: entry.id, grp_entry: grp_entry.id, sa_p: sa_p.id, sa_id: sa_user.id, lonely_id: lonely.id, lonely_admin_id: lonely_admin.id, lonely_p: lonely_p.id,

  root: root.id, course2: course2.id, asg_lock: asg_lock.id, asg_open: asg_open.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id,
  outsider_p: outsider_p.id, unreg_p: unreg_p.id,
  admin_id: admin.id, teacher_id: teacher.id, s1_id: s1.id, s2_id: s2.id, outsider_id: outsider.id,
  course: course.id, course_long_code: course.long_self_enrollment_code,
  e_s1_uuid: e_s1.uuid, e_s2_uuid: e_s2.uuid, qma_id: qma.id,
  group: group.id, acct_group: acct_group.id,
  topic: topic.id, topic2: topic2.id, topic_ann: topic_ann.id,
  grp_topic: grp_topic.id, acct_grp_topic: acct_grp_topic.id,
  summary: summary.id, grp_summary: grp_summary.id,
  insight: insight.id, insight_entry: insight_entry.id,
  c_file: c_file.id, c_sub_file: c_sub_file.id, c_locked: c_locked.id, c_hidden: c_hidden.id,
  g_file: g_file.id, g_locked: g_locked.id, a_file: a_file.id, u_file: u_file.id,
  att_jwt: att_jwt, mob_token: mob_token.id,
}.to_json)
