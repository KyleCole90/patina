# frozen_string_literal: true
# Seeds slot DB for wave 10 page-k5 K-5 subject course Gate 1 HTTP parity.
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

Account.site_admin
root = Account.default
root.manually_created_courses_account
root.settings[:self_enrollment] = "any"

def mk_user(root, name, admin_account: nil)
  u = User.create!(name: name, short_name: name, sortable_name: name, features_used: "cc_prefs")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  admin_account.account_users.create!(user: u) if admin_account
  token = u.access_tokens.create!(purpose: "w10_page_k5").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

sub = root.sub_accounts.create!(name: "K5 Sub")
sub2 = root.sub_accounts.create!(name: "K5 Classic Sub")
[sub, sub2].each { |a| a.settings[:enable_as_k5_account] = { value: true, locked: true } }
sub2.settings[:use_classic_font_in_k5] = { value: true, locked: true }
root.settings[:k5_accounts] = [sub.id, sub2.id]
root.settings[:k5_classic_font_accounts] = [sub2.id]
root.save!
sub.save!
sub2.save!

kteacher = mk_user(root, "K5 Teacher")
kstudent = mk_user(root, "K5 Student")
selfstudent = mk_user(root, "K5 Self Student")
kadmin = mk_user(root, "K5 Sub Admin", admin_account: sub)
outsider = mk_user(root, "Plain Outsider")

k5_plain = sub.courses.create!(name: "Math", workflow_state: "available")
k5_rich = sub.courses.create!(name: "Science", workflow_state: "available")
k5_classic = sub2.courses.create!(name: "Art", workflow_state: "available")
k5_self = sub.courses.create!(
  name: "Music",
  workflow_state: "available",
  self_enrollment: true,
  open_enrollment: true,
  self_enrollment_code: "K5TEST"
)
plain = root.courses.create!(name: "Plain", workflow_state: "available")

t_user = User.find(kteacher[:id])
s_user = User.find(kstudent[:id])
ss_user = User.find(selfstudent[:id])
o_user = User.find(outsider[:id])

[k5_plain, k5_rich, k5_classic].each do |c|
  c.enroll_teacher(t_user, enrollment_state: "active")
  c.enroll_student(s_user, enrollment_state: "active")
end
k5_self.enroll_teacher(t_user, enrollment_state: "active")
e_self = k5_self.enroll_student(ss_user, enrollment_state: "active")
e_self.update!(self_enrolled: true)
plain.enroll_student(o_user, enrollment_state: "active")

# Populate k5_rich with front page, announcement, modules, group, LTI tool,
# tab_configuration, custom grading standard, outcome proficiency, colors/images.
tool = k5_rich.context_external_tools.create!(
  name: "Fake LTI",
  consumer_key: "k",
  shared_secret: "s",
  url: "http://example.com/lti",
  settings: { course_navigation: { enabled: true, text: "Fake LTI" } }
)
k5_rich.update!(
  tab_configuration: [
    { id: 5, hidden: true },
    { id: "context_external_tool_#{tool.id}", hidden: false },
  ],
  course_color: "#07AB99",
  image_url: "http://example.com/img.png",
  banner_image_url: "http://example.com/banner.png",
  syllabus_body: "<p>Important syllabus info</p>",
  hide_final_grades: true
)
k5_rich.wiki_pages.create!(title: "Front Page", body: "<p>Welcome to Science!</p>").set_as_front_page!
k5_rich.announcements.create!(
  title: "Field Trip",
  message: "<p>Bring lunch tomorrow</p>",
  user: t_user,
  posted_at: Time.zone.parse("2026-12-07T12:00:00Z")
)
cat = k5_rich.group_categories.create!(name: "Lab Groups")
k5_rich.groups.create!(name: "Group A", group_category: cat)
mod_pub = k5_rich.context_modules.create!(name: "Unit 1", workflow_state: "active")
asg = k5_rich.assignments.create!(title: "Lab 1", workflow_state: "published")
mod_pub.add_item(type: "assignment", id: asg.id)
k5_rich.context_modules.create!(name: "Unit 2 Draft", workflow_state: "unpublished")
gs = k5_rich.grading_standards.create!(
  title: "Custom 4pt",
  data: [["Exceeds", 0.75], ["Meets", 0.5], ["Developing", 0.0]],
  points_based: true,
  scaling_factor: 4.0
)
k5_rich.update!(grading_standard: gs)
op_sub = OutcomeProficiency.new(context: sub, workflow_state: "active")
op_sub.replace_ratings([
  { description: "Exceeds", points: 4, mastery: false, color: "2B7ABC" },
  { description: "Mastery", points: 3, mastery: true, color: "03893D" },
  { description: "Developing", points: 1, mastery: false, color: "FF0000" },
])
op_sub.save!
op = OutcomeProficiency.new(context: k5_rich, workflow_state: "active")
op.replace_ratings([
  { description: "High", points: 4, mastery: true, color: "00FF00" },
  { description: "Low", points: 1, mastery: false, color: "FF0000" },
])
op.save!

puts JSON.generate({
  users: { kteacher:, kstudent:, selfstudent:, kadmin:, outsider: },
  courses: { k5_plain: k5_plain.id, k5_rich: k5_rich.id, k5_classic: k5_classic.id, k5_self: k5_self.id, plain: plain.id },
})
