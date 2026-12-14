# frozen_string_literal: true

require "json"
require "stringio"

raise "gate requires slot 13" unless ActiveRecord::Base.connection.current_database == "canvas_test_13"
root = Account.default
root.update!(allowed_services: "+avatars")
make_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "w24m#{u.id}@example.com",
                           password: "pass12345", password_confirmation: "pass12345")
  [u, p]
end
admin, ap = make_user.call("Admin")
root.account_users.create!(user: admin)
teacher, tp = make_user.call("Teacher")
course = Course.create!(name: "Mig", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
overviews = {
  "nul" => "null", "tru" => "true", "fal" => "false", "arr" => "[1]", "int" => "5", "flt" => "1.5",
  "str_dt" => '"discussion_topics"', "str_plain" => '"abc"', "str_fm" => '"file_map"', "str_att" => '"attachments"',
  "bad" => "{bad", "empty_att" => '{"attachments":[]}',
  "att_nil" => '{"attachments":[{"migration_id":"a","file_name":"x.txt","path_name":null}]}',
  "att_false" => '{"attachments":[{"migration_id":"a","file_name":"x.txt","path_name":false}]}',
  "att_mix" => '{"attachments":[{"migration_id":"a","file_name":"x.txt","path_name":"d/x.txt"},{"migration_id":"b","file_name":"y.txt"}]}',
  "att_true" => '{"attachments":[{"migration_id":"a","file_name":"x.txt","path_name":true}]}',
  "att_dir" => '{"attachments":[{"migration_id":"a","file_name":"x.txt","path_name":"d/x.txt"},{"migration_id":"b","file_name":"y.txt","path_name":"d/y.txt"}]}',
}
ids = {}
overviews.each do |k, body|
  cm = course.content_migrations.create!(user: teacher, migration_type: "common_cartridge_importer", workflow_state: "exported")
  ov = Attachment.create!(context: cm, uploaded_data: StringIO.new(body), filename: "overview.json",
                          display_name: "overview.json", content_type: "application/json")
  cm.update_columns(overview_attachment_id: ov.id)
  ids["cm_#{k}"] = cm.id
end
# an export with a file, for the listing's attachment json
ce = course.content_exports.create!(user: teacher, export_type: "common_cartridge", workflow_state: "exported")
ce.attachment = Attachment.create!(context: ce, uploaded_data: StringIO.new("zip"), filename: "e.imscc",
                                   display_name: "e.imscc", content_type: "application/zip")
ce.save!
puts({ root: root.id, course: course.id, admin_p: ap.id, teacher_p: tp.id, teacher: teacher.id, ce: ce.id, **ids }.to_json)
