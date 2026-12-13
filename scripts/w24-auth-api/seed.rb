# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w24-auth-api gate 1. Prints one JSON line of ids.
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
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.where(auth_type: "canvas").exists?
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(
    account: root,
    unique_id: "#{name.downcase.tr(" ", ".")}@example.com",
    password: "password123",
    password_confirmation: "password123"
  )
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

user, user_p = make_user(root, "Plain User")
other, other_p = make_user(root, "Other User")
admin, admin_p = make_user(root, "Admin User")
root.account_users.create!(user: admin)
course = Course.create!(name: "Seed Course", account: root, workflow_state: "available")
course.enroll_student(user, enrollment_state: "active")
course.enroll_teacher(other, enrollment_state: "active")
assignment = course.assignments.create!(title: "Seed Assignment", points_possible: 10, submission_types: "online_text_entry")
assignment.submit_homework(user, body: "seed body")
NOW = Time.utc(2026, 12, 10, 12)
def token(pid, **kw)
  t = SessionToken.new(pid, **kw)
  t.created_at = NOW
  t.to_s
end
ids = { root: root.id, user_p: user_p.id, other_p: other_p.id, admin_p: admin_p.id, user: user.id, other: other.id,
        admin: admin.id, course: course.id, assignment: assignment.id }
# EXTRA_SEED
puts ids.to_json
