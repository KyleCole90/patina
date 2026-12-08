# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the fixups gate 1 (Rust bugs wave 18 found).
# Prints one JSON line with the ids the cases use.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

term = root.enrollment_terms.create!(name: "Term One")
course = root.courses.create!(name: "Course One", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

# course tool matched by domain for /external_tools/retrieve
ctool = course.context_external_tools.create!(
  name: "Domain Tool", consumer_key: "key", shared_secret: "secret", domain: "tool.example.com",
  privacy_level: "public", custom_fields: { "a" => "1" }
)
# account tools: account_navigation and user_navigation (a global_navigation
# tool sends every page to Rails: the layout's "global_navigation current page")
atool = root.context_external_tools.create!(
  name: "Acct Tool", consumer_key: "key", shared_secret: "secret", url: "http://acct.example.com/launch",
  privacy_level: "public",
  settings: { account_navigation: { url: "http://acct.example.com/an", text: "Acct Nav" } }
)
anon_tool = root.context_external_tools.create!(
  name: "Anon Acct Tool", consumer_key: "key", shared_secret: "secret", url: "http://anon.example.com/launch",
  privacy_level: "anonymous",
  settings: { account_navigation: { url: "http://anon.example.com/an", text: "Anon Nav", display_type: "borderless" } }
)
utool = root.context_external_tools.create!(
  name: "User Tool", consumer_key: "key", shared_secret: "secret", url: "http://user.example.com/launch",
  privacy_level: "public", settings: { user_navigation: { url: "http://user.example.com/un", text: "User Nav" } }
)
uanon = root.context_external_tools.create!(
  name: "User Anon Tool", consumer_key: "key", shared_secret: "secret", url: "http://user.example.com/launch2",
  privacy_level: "anonymous", settings: { user_navigation: { url: "http://user.example.com/un2", text: "U2", windowTarget: "_blank" } }
)
# an assignment whose external tool tag matches no tool
asg = course.assignments.create!(title: "Ext", submission_types: "external_tool", points_possible: 10, workflow_state: "published")
asg.build_external_tool_tag(url: "http://nomatch.example.org/x", content_type: "ContextExternalTool").save!
[course, root].each { |c| c.update_columns(lti_context_id: nil) }
DeveloperKey.delete_all

Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, ctool: ctool.id, atool: atool.id, anon_tool: anon_tool.id, utool: utool.id, uanon: uanon.id,
  asg: asg.id, admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id
)
