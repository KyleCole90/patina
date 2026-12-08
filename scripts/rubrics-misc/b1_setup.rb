# frozen_string_literal: true
# Gate 1 world for batch 1: openid-configuration, ActionNotFound rubric
# routes, legal redirects, equation images, user rubrics/outcomes refusals,
# undelete_item, usage reports, the developer keys page.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
root = Account.default
sub = root.sub_accounts.create!(name: "Sub")
mk = lambda do |name|
  u = User.create!(name:, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  [u, p]
end
admin, adminp = mk.call("admin")
root.account_users.create!(user: admin)
subadmin, subadminp = mk.call("subadmin")
sub.account_users.create!(user: subadmin)
out = { root: root.id, sub: sub.id, root_gid: root.global_id, root_domain: root.domain, admin_pid: adminp.id, subadmin_pid: subadminp.id, admin: admin.id, subadmin: subadmin.id }
%w[a b].each do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t, tp = mk.call("teacher#{side}")
  course.enroll_teacher(t, enrollment_state: "active")
  s, sp = mk.call("student#{side}")
  course.enroll_student(s, enrollment_state: "active")
  gc = course.group_categories.create!(name: "GC #{side}")
  gc.destroy
  ag = course.assignment_groups.create!(name: "AG #{side}")
  ag.destroy
  group = course.groups.create!(name: "G #{side}")
  out[side] = { course: course.id, teacher: t.id, tpid: tp.id, student: s.id, spid: sp.id, gc: gc.id, ag: ag.id, group: group.id }
end
out[:jwt] = Canvas::Security.create_jwt({ user_id: admin.id, root_account_global_id: root.global_id, root_account_domain: root.domain }, 1.hour.from_now)
out[:jwt_expired] = Canvas::Security.create_jwt({ user_id: admin.id, root_account_global_id: root.global_id, root_account_domain: root.domain }, 1.hour.ago)
out[:jwt_missing] = Canvas::Security.create_jwt({ user_id: admin.id, root_account_global_id: 987_654, root_account_domain: nil }, 1.hour.from_now)
out[:jwt_strid] = Canvas::Security.create_jwt({ user_id: admin.id, root_account_global_id: "#{root.id}abc" }, 1.hour.from_now)
puts out.to_json
