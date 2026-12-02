# frozen_string_literal: true
# Twin worlds for Batch 2: rubric_associations create/update/destroy + /users/:id/rubrics + auditable assignment delete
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
outcome = root.created_learning_outcomes.create!(
  short_description: "O1",
  rubric_criterion: { mastery_points: 3, ratings: [{ description: "Good", points: 5 }, { description: "Bad", points: 0 }] }
)
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", course_code: "C#{side}", account: root, workflow_state: "available")
  course2 = Course.create!(name: "Course2 #{side}", course_code: "C2#{side}", account: root, workflow_state: "available")
  t1 = User.create!(name: "teacher1 #{side}", short_name: "teacher1 #{side}", workflow_state: "registered")
  t1p = t1.pseudonyms.create!(unique_id: "teacher1#{side}@example.com", account: root)
  course.enroll_teacher(t1, enrollment_state: "active")
  course2.enroll_teacher(t1, enrollment_state: "active")
  s1 = User.create!(name: "student1 #{side}", short_name: "student1 #{side}", workflow_state: "registered")
  s1p = s1.pseudonyms.create!(unique_id: "student1#{side}@example.com", account: root)
  course.enroll_student(s1, enrollment_state: "active")
  admin = User.create!(name: "admin #{side}", short_name: "admin #{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  root.account_users.create!(user: admin)

  mk = lambda do |ctx, title, with_outcome: false|
    r = Rubric.new(context: ctx, title: "#{title} #{side}", user: t1)
    data = [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] }]
    if with_outcome
      data << { id: "c2", description: "O1", points: 5, learning_outcome_id: outcome.id, mastery_points: 3, ratings: [{ id: "r3", description: "Good", points: 5 }, { id: "r4", description: "Bad", points: 0 }] }
    end
    r.data = data
    r.points_possible = with_outcome ? 10 : 5
    r.save!
    r
  end

  r1 = mk.call(course, "R1", with_outcome: true)
  r2 = mk.call(course, "R2")
  r_other = mk.call(course2, "ROther")
  a1 = course.assignments.create!(title: "A1 #{side}", points_possible: 10, workflow_state: "published")
  a2 = course.assignments.create!(title: "A2 #{side}", points_possible: 10, workflow_state: "published")
  a_anon = course.assignments.create!(title: "AAnon #{side}", points_possible: 10, workflow_state: "published", anonymous_grading: true, moderated_grading: true, grader_count: 1)

  g1 = r1.associate_with(a1, course, purpose: "grading", use_for_grading: false)
  g_anon = r1.associate_with(a_anon, course, purpose: "grading", use_for_grading: false)

  acct = root.sub_accounts.create!(name: "Sub #{side}")
  r_acct = mk.call(acct, "RAcct")
  b_acct = r_acct.associate_with(acct, acct, purpose: "bookmark")

  b_user = r2.associate_with(course, course, purpose: "bookmark")
  b_user.update_columns(context_type: "User", context_id: t1.id, bookmarked: true)

  [side, {
    course: course.id, course2: course2.id, acct: acct.id,
    t1: t1.id, t1p: t1p.id, s1: s1.id, s1p: s1p.id, admin: admin.id, ap: ap.id,
    r1: r1.id, r2: r2.id, r_other: r_other.id, r_acct: r_acct.id,
    a1: a1.id, a2: a2.id, a_anon: a_anon.id,
    g1: g1.id, g_anon: g_anon.id, b_acct: b_acct.id, b_user: b_user.id,
  }]
end
puts({ sides: }.to_json)
