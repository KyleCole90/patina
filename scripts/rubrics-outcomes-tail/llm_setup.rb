# frozen_string_literal: true
# Twin worlds for Batch 5: rubrics#llm_criteria and rubrics#llm_regenerate_criteria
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
root.enable_feature!(:enhanced_rubrics)
root.allow_feature!(:ai_rubrics)
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", course_code: "C#{side}", account: root, workflow_state: "available")
  course.enable_feature!(:ai_rubrics)
  course_off = Course.create!(name: "CourseOff #{side}", course_code: "CO#{side}", account: root, workflow_state: "available")
  course_off.disable_feature!(:ai_rubrics)
  t1 = User.create!(name: "teacher1 #{side}", short_name: "teacher1 #{side}", workflow_state: "registered")
  t1p = t1.pseudonyms.create!(unique_id: "teacher1#{side}@example.com", account: root)
  course.enroll_teacher(t1, enrollment_state: "active")
  course_off.enroll_teacher(t1, enrollment_state: "active")
  s1 = User.create!(name: "student1 #{side}", short_name: "student1 #{side}", workflow_state: "registered")
  s1p = s1.pseudonyms.create!(unique_id: "student1#{side}@example.com", account: root)
  course.enroll_student(s1, enrollment_state: "active")
  a1 = course.assignments.create!(title: "A1 #{side}", description: "<p>Write an essay</p>", points_possible: 100, workflow_state: "published")
  a_off = course_off.assignments.create!(title: "AOff #{side}", points_possible: 10, workflow_state: "published")
  [side, {
    course: course.id, course_off: course_off.id,
    t1: t1.id, t1p: t1p.id, s1: s1.id, s1p: s1p.id,
    a1: a1.id, a_off: a_off.id,
  }]
end
puts({ sides: }.to_json)
