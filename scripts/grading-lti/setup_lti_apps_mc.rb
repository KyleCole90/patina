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
root = Account.default
admin = User.create!(name: "MC Admin")
admin_p = admin.pseudonyms.create!(unique_id: "mc_admin@example.com", account: root).id
root.account_users.create!(user: admin)
student = User.create!(name: "MC Student")
student_p = student.pseudonyms.create!(unique_id: "mc_student@example.com", account: root).id
master = root.courses.create!(name: "MC Master", workflow_state: "available")
child = root.courses.create!(name: "MC Child", workflow_state: "available")
child.enroll_student(student, enrollment_state: "active")
template = MasterCourses::MasterTemplate.set_as_master_course(master)
sub = template.add_child_course!(child)
mk = ->(ctx, name) { ctx.context_external_tools.create!(name:, consumer_key: "k", shared_secret: "s", url: "https://mc.example.com/#{name.tr(" ", "_")}") }
t_locked = mk.(master, "A Locked")
t_free = mk.(master, "B Free")
mk.(root, "C Account Tool")
template.create_content_tag_for!(t_locked, restrictions: { content: true, settings: false })
template.create_content_tag_for!(t_free, restrictions: {})
c_locked = mk.(child, "A Locked")
c_locked.update_columns(migration_id: template.migration_id_for(t_locked))
c_free = mk.(child, "B Free")
c_free.update_columns(migration_id: template.migration_id_for(t_free))
mk.(child, "D Own")
sub.create_content_tag_for!(c_locked, migration_id: c_locked.migration_id) rescue nil
MasterCourses::MasterContentTag.where(migration_id: c_locked.migration_id).update_all(restrictions: { content: true, settings: false })
puts({ root_id: root.id, master_id: master.id, child_id: child.id, admin_p:, student_p: }.to_json)
