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
term = root.enrollment_terms.create!(name: "Spring 2027", start_at: 1.month.ago, end_at: 6.months.from_now)
past = root.enrollment_terms.create!(name: "Past", start_at: 2.years.ago, end_at: 1.year.ago)

# pairs of identical courses (Rails, Rust); every course gets its own users so
# users.updated_at touches can be compared
pairs = {}
base = Time.now.utc.change(sec: 0)
%w[future past unrestrict term_change same_state].each do |label|
  pairs[label] = [0, 1].map do |i|
    attrs = { name: "#{label} #{i}", course_code: label, workflow_state: "available", enrollment_term: term }
    attrs.merge!(restrict_enrollments_to_course_dates: true, start_at: base - 2.days, conclude_at: base + 30.days) if label == "unrestrict"
    c = root.courses.create!(attrs)
    t = mk_user(root, "T #{label} #{i}")
    s = mk_user(root, "S #{label} #{i}")
    s2 = mk_user(root, "S2 #{label} #{i}")
    c.enroll_teacher(User.find(t[:id]), enrollment_state: "active")
    c.enroll_student(User.find(s[:id]), enrollment_state: "active")
    c.enroll_student(User.find(s2[:id]), enrollment_state: "invited")
    sec = c.course_sections.create!(name: "dated", start_at: base - 1.day, end_at: base + 10.days, restrict_enrollments_to_section_dates: true)
    s3 = mk_user(root, "S3 #{label} #{i}")
    c.enroll_student(User.find(s3[:id]), enrollment_state: "active", section: sec)
    c.enrollments.each { |e| e.enrollment_state.ensure_current_state }
    { id: c.id, teacher: t }
  end
end
admin = mk_user(root, "Admin", admin: true)
outsider = mk_user(root, "Outsider")
sleep 2
puts({ pairs:, term: term.id, past: past.id, admin:, outsider:, t0: Time.now.utc.iso8601 }.to_json)
