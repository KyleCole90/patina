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
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
out = { root_id: root.id }
%w[r u].each do |tw|
  t, tp = mk.("MS T #{tw}")
  c = root.courses.create!(name: "MS", course_code: "MS", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  s1 = User.create!(name: "MS S1"); s2 = User.create!(name: "MS S2")
  c.enroll_student(s1, enrollment_state: "active"); c.enroll_student(s2, enrollment_state: "active")
  cat = c.group_categories.create!(name: "MS Cat")
  ga = cat.groups.create!(name: "GA", context: c)
  gb = cat.groups.create!(name: "GB", context: c)
  ga.add_user(s2)
  c.assignments.create!(title: "Group A", points_possible: 10, group_category: cat, due_at: 2.days.from_now, workflow_state: "published")
  c.assignments.create!(title: "Plain", points_possible: 10, due_at: 3.days.from_now, workflow_state: "published")
  ov = c.assignments.create!(title: "Group Ovr", points_possible: 10, group_category: cat, due_at: 4.days.from_now,
                             only_visible_to_overrides: true, workflow_state: "published")
  o = ov.assignment_overrides.create!(set: ga, due_at: 5.days.from_now, due_at_overridden: true)
  o.update!(due_at: 5.days.from_now)
  out[tw] = { course_id: c.id, p: tp, s1: s1.id, s2: s2.id, ga: ga.id, gb: gb.id }
end
puts out.to_json
