# frozen_string_literal: true

# Gate 1 seed for accounts-lazy: a course world under its own root account,
# a Site Admin with one admin, and no Default Account and no
# default_account_id setting. Prints one JSON line of ids.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!

site_admin = Account.site_admin(force_create: true)
root = Account.create!(name: "Root")
def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")
sa_user, sa_p = make_user(root, "Site Adminuser")
site_admin.account_users.create!(user: sa_user)
admin, admin_p = make_user(root, "Root Admin")
root.account_users.create!(user: admin)
course = Course.create!(name: "Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "A1", points_possible: 10, due_at: 2.days.from_now, workflow_state: "published")
topic = course.discussion_topics.create!(title: "T1", message: "hi", user: teacher, workflow_state: "active")
page = course.wiki_pages.create!(title: "P1", body: "body")
quiz = course.quizzes.create!(title: "Q1", workflow_state: "available")
quiz.publish!

# block editor rows: a sub-account course and a course group
# with block editor pages and an RCE page, and a student who chose an editor
be = root.sub_accounts.create!(name: "BE")
# block_editor is `state: disabled` (DISABLED_FEATURE): no account can turn it on
course2 = Course.create!(name: "Course BE", account: be, workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
course2.enroll_student(student, enrollment_state: "active")
blocks = { ROOT: { type: { resolvedName: "PageBlock" }, nodes: [] } }.to_json
page2 = course2.wiki_pages.create!(title: "BE1", body: "be body")
BlockEditor.create!(context: page2, editor_version: "0.2", blocks:)
page3 = course2.wiki_pages.create!(title: "RCE1", body: "rce body")
course2.wiki.set_front_page_url!(page2.url)
group = course2.groups.create!(name: "G")
group.add_user(student, "accepted")
gpage = group.wiki_pages.create!(title: "GBE", body: "g body")
BlockEditor.create!(context: gpage, editor_version: "0.2", blocks:)
group.wiki.set_front_page_url!(gpage.url)
student.set_preference(:text_editor_preference, "block_editor")

# whatever the setup touched, no Default Account remains
def_id = Setting.get("default_account_id", nil)
Setting.where(name: "default_account_id").delete_all
if def_id
  Role.where(root_account_id: def_id).delete_all
  EnrollmentTerm.where(root_account_id: def_id).delete_all
  AuthenticationProvider.where(account_id: def_id).delete_all
  FeatureFlag.where(context_type: "Account", context_id: def_id).delete_all
  TermsOfService.where(account_id: def_id).delete_all
  Account.where(id: def_id).delete_all
end
raise "default left" if Account.where(name: "Default Account").exists?

puts({ root: root.id, site_admin: site_admin.id, course: course.id, asg: asg.id, topic: topic.id, page: page.url, quiz: quiz.id, student: student.id,
       course2: course2.id, page2: page2.url, page3: page3.url, group: group.id, gpage: gpage.url,
       teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id, sa_p: sa_p.id, admin_p: admin_p.id }.to_json)
