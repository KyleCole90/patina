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
%w[plain gp].each do |kind|
  %w[r u].each do |tw|
    t, tp = mk.("WS T #{kind} #{tw}")
    term = root.enrollment_terms.create!(name: "WS #{kind} #{tw}")
    c = root.courses.create!(name: "WS #{kind}", course_code: "WS", workflow_state: "available", enrollment_term: term)
    c.enroll_teacher(t, enrollment_state: "active")
    s1 = User.create!(name: "WS S1"); s2 = User.create!(name: "WS S2")
    c.enroll_student(s1, enrollment_state: "active"); c.enroll_student(s2, enrollment_state: "active")
    g1 = c.assignment_groups.create!(name: "G1", group_weight: 30)
    g2 = c.assignment_groups.create!(name: "G2", group_weight: 70)
    if kind == "gp"
      gs = root.grading_period_groups.create!(title: "WS GPG")
      gs.enrollment_terms << term
      gs.grading_periods.create!(title: "P1", start_date: 2.months.ago, end_date: 2.months.from_now)
    end
    a1 = c.assignments.create!(title: "A1", points_possible: 10, assignment_group: g1, due_at: 1.day.ago)
    a2 = c.assignments.create!(title: "A2", points_possible: 20, assignment_group: g2, due_at: 1.day.ago)
    a1.grade_student(s1, grade: 5, grader: t); a2.grade_student(s1, grade: 20, grader: t)
    a1.grade_student(s2, grade: 10, grader: t)
    out["#{kind}_#{tw}"] = { course_id: c.id, p: tp }
  end
end
puts out.to_json
