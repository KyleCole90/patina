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

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
student = mk_user(root, "Student User")
term = root.enrollment_terms.create!(name: "Spring 2027")

# Pairs of identical courses (one for Rails, one for Rust)
def mk_pair(acct, teacher_id, student_id, label, **attrs)
  [0, 1].map do |i|
    c = acct.courses.create!({ name: "#{label} Base", course_code: "C#{label}", workflow_state: "claimed" }.merge(attrs))
    c.enroll_teacher(User.find(teacher_id), enrollment_state: "active") if teacher_id
    c.enroll_student(User.find(student_id), enrollment_state: "active") if student_id
    c.id
  end
end

c_full = mk_pair(root, nil, nil, "Full")
c_vis = mk_pair(root, teacher[:id], student[:id], "Vis", workflow_state: "available")
c_web = mk_pair(root, teacher[:id], student[:id], "Web", workflow_state: "available")
c_web_json = mk_pair(root, teacher[:id], student[:id], "WebJson", workflow_state: "available")

# Horizon account with learning library flag
h_acct = Account.create!(name: "Horizon Acct")
h_acct.enable_feature!(:horizon_course_setting)
h_acct.enable_feature!(:horizon_learning_library_ms2)
h_acct.horizon_account = true
h_acct.save!
h_admin = mk_user(h_acct, "Horizon Admin")
h_acct.account_users.create!(user: User.find(h_admin[:id]))
c_horizon = mk_pair(h_acct, nil, nil, "Horizon")

puts({
  users: { admin:, teacher:, student:, h_admin: },
  term_id: term.id,
  c_full:,
  c_vis:,
  c_web:,
  c_web_json:,
  c_horizon:,
}.to_json)
