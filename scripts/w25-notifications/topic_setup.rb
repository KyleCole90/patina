# frozen_string_literal: true
# Twin fixtures for New Discussion Topic / New Announcement: section-specific,
# locked, course-group and published-later topics.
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
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
%w[New\ Discussion\ Topic New\ Announcement Announcement\ Created\ By\ You].each { |n| Notification.create!(name: n, category: "TestImmediately") }
def mk(name, root)
  u = User.create!(name: name, workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  u.communication_channels.create!(path: "#{name}@example.com").confirm!
  u
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  s1 = course.course_sections.create!(name: "S1 #{side}")
  s2 = course.course_sections.create!(name: "S2 #{side}")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active", section: s1)
  ta = mk("ta#{side}", root)
  course.enroll_ta(ta, enrollment_state: "active", section: s2, limit_privileges_to_course_section: true)
  designer = mk("designer#{side}", root)
  course.enroll_designer(designer, enrollment_state: "active", section: s2)
  st1 = mk("stone#{side}", root)
  course.enroll_student(st1, enrollment_state: "active", section: s1)
  st2 = mk("sttwo#{side}", root)
  course.enroll_student(st2, enrollment_state: "active", section: s2)
  cat = course.group_categories.create!(name: "Cat #{side}")
  group = course.groups.create!(name: "Group #{side}", group_category: cat)
  group.add_user(st1, "accepted")
  draft = course.discussion_topics.create!(title: "Draft #{side}", message: "<p>later</p>", user: teacher, workflow_state: "unpublished")
  draft.update!(is_section_specific: true, course_sections: [s2])
  [side, { course: course.id, group: group.id, s1: s1.id, s2: s2.id, draft: draft.id, tp: teacher.pseudonyms.first.id,
           sp: st1.pseudonyms.first.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
