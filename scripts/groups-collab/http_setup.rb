# Runs under `rails runner` (test env) for http_diff.py. Empties slot 10's DB,
# builds accounts, courses, sections, users, group categories, groups,
# memberships, collaborations, and conferences, and prints ids/tokens as JSON.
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
root.settings[:allow_assign_to_differentiation_tags] = true
root.save!
sub = root.sub_accounts.create!(name: "Sub Account", root_account: root)

def make_user(name, sis: nil)
  u = User.create!(name:, short_name: name, sortable_name: "#{name}, Test")
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default, sis_user_id: sis)
  [u, u.access_tokens.create!(purpose: "test").full_token, p.id]
end

out = {}
users = {}
[
  ["admin", "adm_sis"],
  ["teacher", "tch_sis"],
  ["ta", "ta_sis"],
  ["student1", "stu1_sis"],
  ["student2", "stu2_sis"],
  ["student3", "stu3_sis"],
  ["inactive_student", "stu4_sis"],
  ["outsider", nil]
].each do |name, sis|
  u, tok, pid = make_user(name, sis:)
  users[name] = u
  out[name] = tok
  out["#{name}_pseudonym"] = pid
  out["#{name}_id"] = u.id
end

root.account_users.create!(user: users["admin"])

course = root.courses.create!(name: "Biology 101", course_code: "BIO101")
course.offer!
sec1 = course.course_sections.create!(name: "Section A", sis_source_id: "sec_a")
sec2 = course.course_sections.create!(name: "Section B", sis_source_id: "sec_b")

course.enroll_teacher(users["teacher"], enrollment_state: "active", section: sec1)
ta_enr = course.enroll_ta(users["ta"], enrollment_state: "active", section: sec1)
ta_enr.update!(limit_privileges_to_course_section: true)
course.enroll_student(users["student1"], enrollment_state: "active", section: sec1)
course.enroll_student(users["student2"], enrollment_state: "active", section: sec1)
course.enroll_student(users["student3"], enrollment_state: "active", section: sec2)
inact = course.enroll_student(users["inactive_student"], enrollment_state: "active", section: sec1)
inact.deactivate

unpub_course = root.courses.create!(name: "Unpublished 101")
unpub_course.enroll_teacher(users["teacher"], enrollment_state: "active")
unpub_course.enroll_student(users["student1"], enrollment_state: "active")

cat_course = course.group_categories.create!(
  name: "Project Groups",
  self_signup: "enabled",
  group_limit: 2,
  auto_leader: "first",
  sis_source_id: "cat_sis_1"
)
cat_restricted = course.group_categories.create!(
  name: "Section Groups",
  self_signup: "restricted",
  group_limit: 3
)
cat_student_org = GroupCategory.student_organized_for(course)
cat_noncollab = course.group_categories.create!(
  name: "Diff Tags",
  non_collaborative: true,
  sis_source_id: "tag_cat_1"
)
cat_acct = root.group_categories.create!(name: "Account Category")
cat_communities = GroupCategory.communities_for(root)

grp1 = cat_course.groups.create!(
  name: "Alpha Group",
  description: "First group",
  context: course,
  max_membership: 2,
  sis_source_id: "grp_sis_1"
)
gm1 = grp1.add_user(users["student1"])
gm2 = grp1.add_user(users["student2"])
grp1.update!(leader: users["student1"])

grp2 = cat_course.groups.create!(
  name: "Beta Group",
  context: course,
  join_level: "parent_context_auto_join"
)
gm3 = grp2.invite_user(users["student3"])

grp3 = cat_restricted.groups.create!(
  name: "Sec1 Group",
  context: course
)
grp3.add_user(users["student1"])

grp_tag1 = cat_noncollab.groups.create!(
  name: "Tag A",
  context: course,
  non_collaborative: true,
  sis_source_id: "tag_sis_1"
)
grp_tag1.add_user(users["student1"])

grp_tag2 = cat_noncollab.groups.create!(
  name: "Tag B",
  context: course,
  non_collaborative: true
)
grp_tag2.add_user(users["student2"])

grp_acct = cat_acct.groups.create!(
  name: "Acct Group",
  context: root,
  join_level: "parent_context_auto_join"
)
grp_acct.add_user(users["student1"])

grp_comm = cat_communities.groups.create!(
  name: "Community 1",
  context: root,
  join_level: "invitation_only"
)
grp_comm.add_user(users["student1"])
grp_comm.update!(leader: users["student1"])

PluginSetting.new(name: "etherpad", settings: {}).save!

collab_course = Collaboration.create!(
  context: course,
  user: users["teacher"],
  title: "Course Doc",
  description: "Shared notes",
  collaboration_type: "Google Docs",
  document_id: "doc_123"
)
collab_course.collaborators.create!(user: users["teacher"])
collab_course.collaborators.create!(user: users["student1"])

collab_group = Collaboration.create!(
  context: grp1,
  user: users["student1"],
  title: "Group Doc",
  collaboration_type: "Google Docs",
  document_id: "doc_456"
)
collab_group.collaborators.create!(user: users["student1"])
collab_group.collaborators.create!(user: users["student2"])

plugin = PluginSetting.create!(name: "wimba")
plugin.update_attribute(:settings, { domain: "wimba.test" })

conf_course_new = course.web_conferences.create!(
  user: users["teacher"],
  title: "Live Conf",
  description: "Course meeting",
  conference_type: "Wimba",
  duration: 60,
  users: [users["teacher"], users["student1"]]
)
conf_course_closed = course.web_conferences.create!(
  user: users["teacher"],
  title: "Past Conf",
  conference_type: "Wimba",
  duration: 30,
  users: [users["teacher"], users["student1"]]
)
conf_course_closed.update_columns(started_at: 2.hours.ago, ended_at: 1.hour.ago)

conf_group = grp1.web_conferences.create!(
  user: users["student1"],
  title: "Group Conf",
  conference_type: "Wimba",
  duration: 45,
  users: [users["student1"], users["student2"]]
)

out.merge!(
  root: root.id, sub: sub.id,
  course: course.id, unpub_course: unpub_course.id,
  sec1: sec1.id, sec2: sec2.id,
  cat_course: cat_course.id, cat_restricted: cat_restricted.id,
  cat_student_org: cat_student_org.id, cat_noncollab: cat_noncollab.id,
  cat_acct: cat_acct.id, cat_communities: cat_communities.id,
  grp1: grp1.id, grp2: grp2.id, grp3: grp3.id,
  grp_tag1: grp_tag1.id, grp_tag2: grp_tag2.id,
  grp_acct: grp_acct.id, grp_comm: grp_comm.id,
  gm1: gm1.id, gm2: gm2.id, gm3: gm3.id,
  collab_course: collab_course.id, collab_group: collab_group.id,
  conf_course_new: conf_course_new.id, conf_course_closed: conf_course_closed.id,
  conf_group: conf_group.id
)
puts JSON.generate(out)
