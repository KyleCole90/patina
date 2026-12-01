# frozen_string_literal: true
# Gate 1 fixture for SpeedGrader's comment with a file (PUT .../submissions/:id.text,
# multipart attachments[0][uploaded_data]), twin sides a (Rails) and b (Rust).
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
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
sides = %w[a b].to_h do |side|
  Timecop.freeze(now) do
    course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
    mk = lambda do |name|
      u = User.create!(name: "#{name} #{side}", workflow_state: "registered")
      p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "")}#{side}@example.com", account: root)
      [u, p]
    end
    t, tp = mk.call("Dedicated Teacher1")
    course.enroll_teacher(t, enrollment_state: "active")
    s1, sp = mk.call("Hardworking Student1")
    course.enroll_student(s1, enrollment_state: "active")
    s2, s2p = mk.call("Hardworking Student2")
    course.enroll_student(s2, enrollment_state: "active")
    a = course.assignments.create!(name: "assignment with rubric", points_possible: 10)
    a.submit_homework(s1, body: "first student submission text")
    [side, { course: course.id, asg: a.id, s1: s1.id, s2: s2.id, teacher: t.id, teacher_p: tp.id, student_p: sp.id, other_p: s2p.id }]
  end
end
puts({ now: now.iso8601, sides: }.to_json)
