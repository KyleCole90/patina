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

def course_with(root, label, n_graded)
  c = root.courses.create!(name: "Feedback #{label}", course_code: "FB#{label}", workflow_state: "available")
  t = mk_user(root, "T #{label}")
  s = mk_user(root, "S #{label}")
  c.enroll_teacher(User.find(t[:id]), enrollment_state: "active")
  c.enroll_student(User.find(s[:id]), enrollment_state: "active")
  teacher = User.find(t[:id])
  n_graded.times do |i|
    gt = %w[points pass_fail letter_grade percent][i % 4]
    a = c.assignments.create!(title: "Graded #{i} <b>&", points_possible: 10, grading_type: gt, submission_types: "online_text_entry")
    a.submit_homework(User.find(s[:id]), body: "x") if i.even?
    grade = { "points" => "7", "pass_fail" => "complete", "letter_grade" => "B", "percent" => "70%" }[gt]
    a.grade_student(User.find(s[:id]), grade:, grader: teacher)
    a.submission_for_student(User.find(s[:id])).add_comment(author: teacher, comment: "nice \"work\" #{i}") if i < 2
  end
  { id: c.id, teacher: t, student: s }
end
outsider = mk_user(root, "Outsider")
puts({ one: course_with(root, "one", 1), four: course_with(root, "four", 4), six: course_with(root, "six", 6),
       none: course_with(root, "none", 0), outsider: }.to_json)
