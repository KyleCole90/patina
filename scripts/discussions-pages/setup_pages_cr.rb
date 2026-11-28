# frozen_string_literal: true
# Seeds a conditional-release course with wiki pages backed by assignments
# for http_diff_pages_cr.py (slot 10). Prints one JSON line.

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
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "pages_cr_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

course = Course.create!(name: "CR", account: root, workflow_state: "available")
course.update!(conditional_release: true)
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
other, o_tok = make_user(root, "other")
observer, ob_tok = make_user(root, "observer")
outsider, x_tok = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

plain = course.wiki_pages.create!(title: "Plain", body: "<p>plain</p>")
all = course.wiki_pages.create!(title: "All", body: "<p>all</p>")
all.assignment = course.assignments.create!(title: "All A", submission_types: "wiki_page", due_at: now + 2.days)
all.save!
ovr = course.wiki_pages.create!(title: "Ovr", body: "<p>ovr</p>")
a = course.assignments.create!(title: "Ovr A", submission_types: "wiki_page", only_visible_to_overrides: true)
ao = a.assignment_overrides.create!
ao.assignment_override_students.create!(user: student)
ovr.assignment = a
ovr.save!

sec = course.default_section
sec2 = course.course_sections.create!(name: "S2")
one = course.wiki_pages.create!(title: "One Sec", body: "<p>one</p>")
oa = course.assignments.create!(title: "One A", submission_types: "wiki_page", due_at: now + 3.days)
oa.assignment_overrides.create!(set: sec, due_at: now + 5.days, due_at_overridden: true)
one.assignment = oa
one.save!
two = course.wiki_pages.create!(title: "Two Sec", body: "<p>two</p>")
ta = course.assignments.create!(title: "Two A", submission_types: "wiki_page", due_at: now + 3.days)
ta.assignment_overrides.create!(set: sec, due_at: now + 4.days, due_at_overridden: true)
ta.assignment_overrides.create!(set: sec2, due_at: now + 6.days, due_at_overridden: true)
two.assignment = ta
two.save!

# a pair to duplicate, one per side
dup = %w[A B].map do |x|
  pg = course.wiki_pages.create!(title: "Dup #{x}", body: "<p>dup</p>")
  pg.assignment = course.assignments.create!(title: "Dup #{x}", submission_types: "wiki_page", due_at: now + 4.days)
  pg.save!
  pg.url
end
puts JSON.generate(
  dup_a: dup[0], dup_b: dup[1],
  now: now.iso8601, course_id: course.id,
  teacher: t_tok, student: s_tok, other: o_tok, observer: ob_tok, outsider: x_tok,
  plain: plain.url, all: all.url, ovr: ovr.url, one: one.url, two: two.url, all_id: all.id
)
