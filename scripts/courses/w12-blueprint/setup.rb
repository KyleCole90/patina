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

admin = mk_user(root, "Admin", admin: true)
teacher = mk_user(root, "Teacher")
labels = %w[set set_restrict restrict by_type unset reset web teacher students]
pairs = labels.to_h do |label|
  ids = [0, 1].map do |i|
    c = root.courses.create!(name: "BP #{label} #{i}", workflow_state: "claimed")
    c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
    MasterCourses::MasterTemplate.set_as_master_course(c) if %w[restrict by_type unset reset].include?(label)
    MasterCourses::MasterTemplate.remove_as_master_course(c) if label == "reset"
    c.enroll_student(User.create!(name: "S"), enrollment_state: "active") if label == "students"
    c.id
  end
  [label, ids]
end
puts({ users: { admin:, teacher: }, pairs: }.to_json)
