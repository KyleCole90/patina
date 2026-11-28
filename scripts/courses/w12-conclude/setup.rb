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
pairs = %w[plain restricted].to_h do |label|
  ids = [0, 1].map do |i|
    c = root.courses.create!(name: "Concl #{label} #{i}", workflow_state: "available")
    c.update!(restrict_student_past_view: true) if label == "restricted"
    %w[teacher active invited done observer].each do |kind|
      u = User.find(mk_user(root, "#{kind} #{label} #{i}")[:id])
      case kind
      when "teacher" then c.enroll_teacher(u, enrollment_state: "active")
      when "active" then c.enroll_student(u, enrollment_state: "active")
      when "invited" then c.enroll_student(u, enrollment_state: "invited")
      when "done" then c.enroll_student(u, enrollment_state: "completed")
      when "observer" then c.enroll_user(u, "ObserverEnrollment", enrollment_state: "active")
      end
    end
    c.enrollments.each { |e| e.enrollment_state.ensure_current_state }
    c.id
  end
  [label, ids]
end
sleep 2
puts({ users: { admin: }, pairs:, t0: Time.now.utc.iso8601 }.to_json)
