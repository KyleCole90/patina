# frozen_string_literal: true
# Gate 1 fixtures for files#show as JSON on a user's own files (twin sides a and b).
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
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  [u, p]
end
sides = %w[a b].to_h do |side|
  t, tp = mk.call("owner#{side}")
  _o, op = mk.call("other#{side}")
  course = Course.create!(name: "C #{side}", account: root, workflow_state: "available")
  course.enroll_teacher(t, enrollment_state: "active")
  txt = t.attachments.create!(display_name: "file", context: t, uploaded_data: StringIO.new("hello #{side}\n").tap { |s| s.define_singleton_method(:original_filename) { "a_file.txt" }; s.define_singleton_method(:content_type) { "text/plain" } })
  pdf = t.attachments.create!(display_name: "doc.pdf", context: t, uploaded_data: StringIO.new("%PDF-#{side}").tap { |s| s.define_singleton_method(:original_filename) { "doc.pdf" }; s.define_singleton_method(:content_type) { "application/pdf" } })
  [side, { user: t.id, other: op.id, tp: tp.id, op: op.id, txt: txt.id, txt_uuid: txt.uuid, pdf: pdf.id, pdf_uuid: pdf.uuid, course: course.id }]
end
Delayed::Job.delete_all
puts({ sides: }.to_json)
