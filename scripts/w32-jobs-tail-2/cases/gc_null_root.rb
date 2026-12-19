require "/gate/case_helper"
# Attachments::GarbageCollector on InstFS for legacy attachments without a
# root_account_id (Attachment#set_root_account on the saved children), where one duplicate fails: the
# collector's Canvas::Errors.capture_exception(:attachment_garbage_collector)
# report (category, message, data hash) and the broken root.
require "net/http"
def fake(path, body)
  Net::HTTP.post(URI("http://198.18.249.10:9003#{path}"), body.to_json, "Content-Type" => "application/json")
end
gate_case do
  PluginSetting.where(name: "inst_fs").delete_all
  PluginSetting.create!(name: "inst_fs", settings: {}, disabled: false)
  course = Course.find(W[:course]); user = User.find(W[:teacher])
  n = 0
  mk = lambda do |ctx, days, root: nil|
    n += 1
    a = Attachment.new(context: ctx, filename: "export#{n}.imscc", display_name: "export#{n}.imscc",
                       content_type: "application/zip", size: 10 + n, md5: root&.md5 || "md5-#{n}",
                       workflow_state: "processed", file_state: "available", root_attachment: root)
    a.instfs_uuid = format("cccccccc-0000-4000-8000-%012d", n) if root.nil?
    a.save!(validate: false)
    # legacy rows: a root without a root account keeps it null, children infer it on save
    Attachment.where(id: a).update_all(created_at: days.days.ago, root_account_id: nil)
    a.reload
  end
  ex = -> { ContentExport.create!(context: course, user:, export_type: "common_cartridge", workflow_state: "exported") }
  lone = mk.(ex.(), 40)
  shared_root = mk.(ex.(), 40)
  mk.(user, 2, root: shared_root)          # duplicate of this root's file fails: not in the fake
  ok_root = mk.(ex.(), 41)
  mk.(user, 2, root: ok_root)
  Delayed::Job.delete_all
  Attachments::GarbageCollector::ContentExportContextType.delay.delete_content
  puts "SEED uuids=#{[lone, ok_root].map(&:instfs_uuid)}"
end
