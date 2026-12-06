# frozen_string_literal: true

# Gate 1 seed for hits-auth teacher_activity: a section-limited teacher, a
# second section, an unlimited TA, a concluded limited teacher, and an admin.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(name: "Default Account")
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")]
end
t, t_p = mk.call("Teach")
ta, ta_p = mk.call("Assist")
ct, ct_p = mk.call("Concluded")
admin, admin_p = mk.call("Admin")
root.account_users.create!(user: admin)
s1, = mk.call("studentname1")
s2, = mk.call("studentname2")
s3, = mk.call("studentname3")
course = root.courses.create!(name: "coursename1", workflow_state: "available")
sec_b = course.course_sections.create!(name: "Section B")
sec_c = course.course_sections.create!(name: "Section C")
te = course.enroll_teacher(t, enrollment_state: "active")
te.update!(limit_privileges_to_course_section: true)
course.enroll_teacher(t, section: sec_c, enrollment_state: "active", allow_multiple_enrollments: true).update!(limit_privileges_to_course_section: true)
course.enroll_ta(ta, section: sec_b, enrollment_state: "active").update!(limit_privileges_to_course_section: false)
ce = course.enroll_teacher(ct, section: sec_b, enrollment_state: "active")
ce.update!(limit_privileges_to_course_section: true)
ce.conclude
e1 = course.enroll_student(s1, enrollment_state: "active")
e2 = course.enroll_student(s2, section: sec_b, enrollment_state: "active")
e3 = course.enroll_student(s3, section: sec_c, enrollment_state: "active")
puts JSON.generate({ root: root.id, t: t.id, t_p: t_p.id, ta: ta.id, ta_p: ta_p.id, ct: ct.id, ct_p: ct_p.id, admin_p: admin_p.id,
                     course: course.id, s1: s1.id, s2: s2.id, s3: s3.id })
