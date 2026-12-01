# frozen_string_literal: true
# Twin worlds for the rubric_associations#destroy: side a for Rails, b for Rust.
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
crit = { "0" => { description: "Crit", points: 5, ratings: { "0" => { description: "Full", points: 5 }, "1" => { description: "None", points: 0 } } } }
outcome = root.created_learning_outcomes.create!(short_description: "O1", rubric_criterion: { mastery_points: 3, ratings: [{ description: "Good", points: 5 }, { description: "Bad", points: 0 }] })
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "student#{side}", workflow_state: "registered")
  sp = s.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
  course.enroll_student(s, enrollment_state: "active")
  admin = User.create!(name: "admin#{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  root.account_users.create!(user: admin)
  mk = lambda do |ctx, title|
    r = Rubric.new(context: ctx, title: "#{title} #{side}", user: t)
    r.data = [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] },
              { id: "c2", description: "O1", points: 5, learning_outcome_id: outcome.id, mastery_points: 3, ratings: [{ id: "r3", description: "Good", points: 5 }, { id: "r4", description: "Bad", points: 0 }] }]
    r.points_possible = 10
    r.save!
    r
  end
  a1 = course.assignments.create!(title: "A1 #{side}", points_possible: 10)
  r1 = mk.call(course, "R1")
  g1 = r1.associate_with(a1, course, purpose: "grading", use_for_grading: true)
  r2 = mk.call(course, "R2")
  b2 = r2.associate_with(course, course, purpose: "bookmark")
  a3 = course.assignments.create!(title: "A3 #{side}", points_possible: 10)
  r3 = mk.call(course, "R3")
  g3 = r3.associate_with(a3, course, purpose: "grading", use_for_grading: true)
  r3.associate_with(course, course, purpose: "bookmark")
  acct = root.sub_accounts.create!(name: "Sub #{side}")
  r4 = mk.call(acct, "R4")
  b4 = r4.associate_with(acct, acct, purpose: "bookmark")
  [side, { course:, tp: tp.id, sp: sp.id, ap: ap.id, teacher: t.id, student: s.id, admin: admin.id, acct: acct.id,
           g1: g1.id, b2: b2.id, g3: g3.id, b4: b4.id, r1: r1.id, r2: r2.id, r3: r3.id, r4: r4.id, a1: a1.id, a3: a3.id }.transform_values { |v| v.is_a?(Course) ? v.id : v }]
end
puts({ sides: }.to_json)
