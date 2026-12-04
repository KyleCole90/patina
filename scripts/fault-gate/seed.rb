# frozen_string_literal: true

# Fault gate seed: a course with a teacher, a student, an outsider and an
# account admin, plus one of each object the key and Redis sites read.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Ad Min")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Tea Cher")
student, student_p = make_user(root, "Stu Dent")
_, outsider_p = make_user(root, "Out Sider")
course = root.courses.create!(name: "Fault Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
assignment = course.assignments.create!(title: "Essay", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
assignment.submit_homework(student, body: "my essay")
topic = course.discussion_topics.create!(title: "Talk", message: "hello", user: teacher, workflow_state: "active")
topic.reply_from(user: student, text: "reply")
mod = course.context_modules.create!(name: "Mod")
mod.add_item(type: "assignment", id: assignment.id)
page = course.wiki_pages.create!(title: "Wiki", body: "body")
cas = root.authentication_providers.create!(auth_type: "cas", auth_base: "http://cas.invalid")
key = DeveloperKey.create!(account: root, name: "dk", redirect_uri: "http://example.com/cb", scopes: [])
key.developer_key_account_bindings.first&.update!(workflow_state: "on")
trusted = DeveloperKey.create!(account: root, name: "trusted", redirect_uri: "http://example.com/cb", scopes: [], trusted: true)
trusted.developer_key_account_bindings.first&.update!(workflow_state: "on")
tool = course.context_external_tools.create!(name: "tool", url: "http://tool.example.com/launch", consumer_key: "k", shared_secret: "s", privacy_level: "public")
course.enable_feature!(:discussion_summary)
puts({ root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id,
       course: course.id, assignment: assignment.id, topic: topic.id, module: mod.id, page: page.url,
       student: student.id, cas: cas.id, dk: key.global_id, dk_secret: key.api_key,
       trusted: trusted.global_id, tool: tool.id }.to_json)
