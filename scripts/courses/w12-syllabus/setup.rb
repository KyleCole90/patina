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

teacher = mk_user(root, "Teacher")
labels = %w[plain script clear api same unversioned form]
pairs = labels.to_h do |label|
  ids = [0, 1].map do |i|
    c = root.courses.create!(name: "Syl #{label} #{i}", course_code: "SYL", workflow_state: "available",
                             syllabus_body: (label == "plain" ? nil : "<p>old body</p>"))
    c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
    Version.where(versionable: c).delete_all if label == "unversioned"
    c.id
  end
  [label, ids]
end
sleep 1
puts({ users: { teacher: }, pairs:, t0: Time.now.utc.iso8601 }.to_json)
