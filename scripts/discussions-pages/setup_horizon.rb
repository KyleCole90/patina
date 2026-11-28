# frozen_string_literal: true
# Seeds a horizon course with wiki pages, one with an estimated duration,
# for http_diff_horizon.py (slot 10). Prints one JSON line.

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
  tok = u.access_tokens.create!(purpose: "horizon_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

root.enable_feature!(:horizon_course_setting)
root.horizon_account = true
root.save!
course = Course.create!(name: "H", account: root, workflow_state: "available")
course.update!(horizon_course: true)
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
timed = course.wiki_pages.create!(title: "Timed", body: "<p>t</p>", workflow_state: "active", created_at: now, updated_at: now)
EstimatedDuration.create!(wiki_page: timed, duration: "PT5M")
plain = course.wiki_pages.create!(title: "Plain", body: "<p>p</p>", workflow_state: "active", created_at: now, updated_at: now)
# per-side pages for duration updates: [page url, duration id]
dur = {}
%w[a b].each do |x|
  %w[mins drop].each do |k|
    pg = course.wiki_pages.create!(title: "Dur #{k} #{x.upcase}", body: "<p>d</p>", workflow_state: "active")
    ed = EstimatedDuration.create!(wiki_page: pg, duration: "PT5M")
    dur["#{k}_#{x}"] = [pg.url, ed.id]
  end
  dur["none_#{x}"] = [course.wiki_pages.create!(title: "Dur none #{x.upcase}", body: "<p>d</p>", workflow_state: "active").url, nil]
end
puts({ now: now.iso8601, course_id: course.id, teacher: t_tok, student: s_tok, timed: timed.url, plain: plain.url, dur: dur,
       plain_a: course.wiki_pages.create!(title: "Edit A", workflow_state: "active").url,
       plain_b: course.wiki_pages.create!(title: "Edit B", workflow_state: "active").url }.to_json)
