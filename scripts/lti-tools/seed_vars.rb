# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for lti-tools wave 21 custom variable expansion gate 1.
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
root.update!(default_time_zone: "Alaska")
Account.clear_special_account_cache!(force: true)

def make_user(root, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One", "Hawaii")
s1, s1_p = make_user(root, "Student One", nil)
_outsider, outsider_p = make_user(root, "Out Sider")

term = root.enrollment_terms.create!(name: "Term One")
course = root.courses.create!(name: "Vars Course", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

tool = course.context_external_tools.create!(
  name: "Vars Tool", consumer_key: "key", shared_secret: "secret", domain: "vars.example.com",
  privacy_level: "anonymous",
  custom_fields: {
    "custom_time_zone" => "$Person.address.timezone",
    "ctx_title" => "$Context.title",
    "cid" => "$Canvas.course.id",
    "uid" => "$Canvas.user.id",
    "price" => "$5.00",
    "tpl" => "tz=${Person.address.timezone};c=${Canvas.course.id}",
  },
  settings: {
    course_navigation: { url: "http://vars.example.com/nav", text: "Vars Nav" },
  }
)

asg = course.assignments.create!(title: "Vars Asg", submission_types: "external_tool", points_possible: 25, workflow_state: "published")
asg.build_external_tool_tag(url: "http://vars.example.com/one", content_type: "ContextExternalTool").save!

[course, root].each { |c| c.update_columns(lti_context_id: nil) }
Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, tool: tool.id, asg: asg.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id
)
