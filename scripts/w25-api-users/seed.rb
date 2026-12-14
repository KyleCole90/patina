# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w25-api-users gate 1. Prints one JSON line of ids.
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

# browser_locale saves (`User#infer_defaults` on `update_attribute`)
named, named_p = make_user(root, "Named Later")
named.update_columns(name: "User", short_name: nil, sortable_name: "User")
shorty, shorty_p = make_user(root, "Shorty Person")
shorty.update_columns(name: "User", short_name: "Jo Smith", sortable_name: "User")
shorty.communication_channels.delete_all
blank, blank_p = make_user(root, "Blank Person")
blank.update_columns(name: "User", short_name: "", sortable_name: "Kept, Sort")
blank.communication_channels.delete_all
bulk, bulk_p = make_user(root, "Bulk  Made Jr")
bulk.update_columns(short_name: "", sortable_name: nil, reminder_time_for_due_dates: nil, reminder_time_for_grading: nil,
                    initial_enrollment_type: "bogus", lti_id: nil, preferences: nil)
nilname, nilname_p = make_user(root, "Nil Name")
nilname.update_columns(name: nil, short_name: nil, sortable_name: "")
# avatars
root.update!(allowed_services: "+avatars")
root.settings[:avatars] = "enabled"
root.save!
att, att_p = make_user(root, "Avatar Attach")
att.update_columns(avatar_image_source: "attachment", avatar_image_url: "/images/thumbnails/12/abcdef", avatar_state: "approved")
ext, ext_p = make_user(root, "Avatar External")
ext.update_columns(avatar_image_source: "external", avatar_image_url: "https://x.instructure.com/a.png", avatar_state: "approved")
course.enroll_student(att, enrollment_state: "active")
ids.merge!(named: named.id, named_p: named_p.id, shorty: shorty.id, shorty_p: shorty_p.id, blank: blank.id, blank_p: blank_p.id,
           bulk: bulk.id, bulk_p: bulk_p.id, nilname: nilname.id, nilname_p: nilname_p.id,
           att: att.id, att_p: att_p.id, ext: ext.id, ext_p: ext_p.id)
key = DeveloperKey.create!(name: "Seed Key", redirect_uri: "https://tool.example/cb", account: nil)
trusted = DeveloperKey.create!(name: "Trusted Key", redirect_uri: "https://tool.example/cb", account: nil, trusted: true)
ids.merge!(key: key.global_id, trusted: trusted.global_id)
# EXTRA_SEED
puts ids.to_json
