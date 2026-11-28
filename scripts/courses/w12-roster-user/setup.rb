# frozen_string_literal: true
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
root.default_enrollment_term
root.allow_self_enrollment!

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.gsub(/\s+/, '_')}@example.com", path_type: "email", workflow_state: "active")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

if ENV["AVATARS"] == "1"
  root.enable_service(:avatars)
  root.settings[:avatars] = "enabled_pending"
  root.save!
end
c = root.courses.create!(name: "Roster Course", course_code: "RC", workflow_state: "available")
sec2 = c.course_sections.create!(name: "Section Two")
u = {}
%w[teacher ta s1 s2 s3 observer outsider].each { |n| u[n.to_sym] = mk_user(root, "#{n.capitalize} Person") }
User.find(u[:s1][:id]).update!(pronouns: "they/them") rescue nil
User.find(u[:s2][:id]).update!(avatar_state: "submitted") if ENV["AVATARS"] == "1"
c.enroll_teacher(User.find(u[:teacher][:id]), enrollment_state: "active")
c.enroll_ta(User.find(u[:ta][:id]), enrollment_state: "active")
c.enroll_student(User.find(u[:s1][:id]), enrollment_state: "active")
c.enroll_student(User.find(u[:s1][:id]), enrollment_state: "active", section: sec2, allow_multiple_enrollments: true)
c.enroll_student(User.find(u[:s2][:id]), enrollment_state: "active")
c.enroll_student(User.find(u[:s3][:id]), enrollment_state: "active")
obs = c.enroll_user(User.find(u[:observer][:id]), "ObserverEnrollment", enrollment_state: "active")
obs.update!(associated_user_id: u[:s1][:id])
topic = c.discussion_topics.create!(title: "T", message: "m")
topic.discussion_entries.create!(message: "hello", user: User.find(u[:s3][:id]))
nobody = mk_user(root, "Not Enrolled")
puts({ course: c.id, users: u, nobody: }.to_json)
