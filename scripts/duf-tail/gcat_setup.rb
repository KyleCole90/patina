# frozen_string_literal: true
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
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  st = User.create!(name: "student#{side}", workflow_state: "registered")
  st.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
  course.enroll_student(st, enrollment_state: "active")
  cat = course.group_categories.create!(name: "watup")
  cat.groups.create!(name: "group1", context: course).add_user(st)
  cat.groups.create!(name: "group2", context: course)
  mk = lambda do |title|
    a = course.assignments.create!(title:, points_possible: 10, submission_types: "discussion_topic")
    a.discussion_topic.update!(title:, message: "m")
    a.discussion_topic
  end
  plain = mk.call("plain")
  replied = mk.call("replied")
  # the spec's "With item" topic: ungraded, with a file
  att = course.attachments.build(uploaded_data: StringIO.new("attachment content"), filename: "content.txt",
                                 display_name: "content.txt", folder: Folder.unfiled_folder(course))
  att.save!
  ug = course.discussion_topics.build(title: "Topic 1", message: "<p>content here</p>", podcast_enabled: true, user: t)
  ug.attachment = att
  ug.saving_user = t
  ug.save!
  ug.publish if ug.unpublished?
  # what `update_attachment_associations` writes where file_association_access is on
  AttachmentAssociation.create!(context: ug, attachment: att, user: t) unless AttachmentAssociation.where(context: ug).exists?
  replied.discussion_entries.create!(user: st, message: "hi")
  [side, { course: course.id, cat: cat.id, plain: plain.id, replied: replied.id, ungraded: ug.id,
           tok: t.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token,
           stok: st.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
