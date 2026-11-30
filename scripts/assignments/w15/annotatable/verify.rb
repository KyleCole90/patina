# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  c = Course.find(ids["course"])
  names = { ids["with_ur"] => "with_ur", ids["no_ur"] => "no_ur", ids["foreign"] => "foreign" }
  atts = c.attachments.order(:id).map do |a|
    [a.display_name, a.filename, a.folder&.full_name, a.locked, a.usage_rights_id == Attachment.find(ids["with_ur"]).usage_rights_id ? "ur" : a.usage_rights_id,
     names[a.root_attachment_id] || a.root_attachment_id.nil?, a.cloned_item_id.nil?, a.migration_id == CC::CCHelper.create_key(Attachment.find(a.root_attachment_id || a.id)) ? "key" : a.migration_id,
     a.workflow_state, a.file_state, a.user_id, a.position, a.need_notify, a.namespace, a.md5, a.size, a.content_type,
     a.category, a.visibility_level, a.modified_at.nil?, a.root_account_id == c.root_account_id]
  end
  folders = c.folders.order(:id).map { |f| [f.name, f.full_name, f.workflow_state, f.unique_type, f.position, f.parent_folder&.name, f.root_account_id == c.root_account_id] }
  asgs = c.assignments.order(:id).map { |a| [a.title, a.submission_types, a.annotatable_attachment&.display_name, a.annotatable_attachment&.folder&.name, a.versions.count, a.workflow_state] }
  src = Attachment.find(ids["with_ur"])
  [side, { atts:, folders:, asgs:, src_cloned: src.cloned_item.present?, cloned_items: ClonedItem.where(original_item: [src, Attachment.find(ids["no_ur"])]).count }]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
