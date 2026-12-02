# frozen_string_literal: true
# Twin worlds for Batch 3: outcomes HTML + outcome_groups HTML + enqueue_outcome_rollup_calculation + global account_chain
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
root.root_outcome_group
sides = %w[a b].to_h do |side|
  acct = root.sub_accounts.create!(name: "Sub #{side}")
  acct_root_og = acct.root_outcome_group
  course = Course.create!(name: "Course #{side}", course_code: "C#{side}", account: acct, workflow_state: "available")
  course_root_og = course.root_outcome_group
  t1 = User.create!(name: "teacher1 #{side}", short_name: "teacher1 #{side}", workflow_state: "registered")
  t1p = t1.pseudonyms.create!(unique_id: "teacher1#{side}@example.com", account: root)
  course.enroll_teacher(t1, enrollment_state: "active")
  s1 = User.create!(name: "student1 #{side}", short_name: "student1 #{side}", workflow_state: "registered")
  s1p = s1.pseudonyms.create!(unique_id: "student1#{side}@example.com", account: root)
  course.enroll_student(s1, enrollment_state: "active")
  admin = User.create!(name: "admin #{side}", short_name: "admin #{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  root.account_users.create!(user: admin)

  a1 = course.assignments.create!(title: "A1 #{side}", points_possible: 10, workflow_state: "published")
  sub1 = a1.find_or_create_submission(s1)

  # Account outcome (available to course via associated_accounts)
  ao = acct.created_learning_outcomes.create!(short_description: "AO #{side}", title: "Acct Outcome #{side}", description: "Acct desc")
  acct_root_og.add_outcome(ao)

  # Course outcome + alignment + result
  co = course.created_learning_outcomes.create!(short_description: "CO #{side}", title: "Course Outcome #{side}", description: "Course desc")
  course_root_og.add_outcome(co)
  al = co.align(a1, course, mastery_type: "points")
  lor = LearningOutcomeResult.create!(
    learning_outcome: co,
    alignment: al,
    user: s1,
    user_uuid: s1.uuid,
    context: course,
    association_object: a1,
    artifact: sub1,
    title: "Res #{side}",
    score: 4,
    possible: 5,
    mastery: true,
    attempt: 1,
    assessed_at: Time.zone.now,
    workflow_state: "active"
  )

  # Extra outcomes/groups for update & destroy
  co_del = course.created_learning_outcomes.create!(short_description: "CODel #{side}", title: "Course Del #{side}")
  course_root_og.add_outcome(co_del)
  ao_del = acct.created_learning_outcomes.create!(short_description: "AODel #{side}", title: "Acct Del #{side}")
  acct_root_og.add_outcome(ao_del)

  cg = course_root_og.child_outcome_groups.create!(title: "CG #{side}", context: course)
  ag = acct_root_og.child_outcome_groups.create!(title: "AG #{side}", context: acct)

  [side, {
    acct: acct.id, course: course.id,
    t1: t1.id, t1p: t1p.id, s1: s1.id, s1p: s1p.id, s1_uuid: s1.uuid,
    admin: admin.id, ap: ap.id,
    a1: a1.id, sub1: sub1.id, acct_root_og: acct_root_og.id, course_root_og: course_root_og.id,
    ao: ao.id, co: co.id, al: al.id, lor: lor.id,
    co_del: co_del.id, ao_del: ao_del.id, cg: cg.id, ag: ag.id,
  }]
end
puts({ sides: }.to_json)
