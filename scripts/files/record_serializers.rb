# Records Ruby attachment_json and folder_json output from canvas_policy_files
# into $OUT for differential_attachment.rs.
require "json"

OUT_FILE = ENV.fetch("OUT")
R = Random.new(4242)
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

def host_for(controller_class, string_ids)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host
end

users = [nil] + User.order(:id).to_a
attachments = Attachment.order(:id).to_a
folders = Folder.order(:id).to_a

include_sets = [
  [],
  ["user"],
  ["usage_rights"],
  ["user", "usage_rights", "context_asset_string"],
  ["enhanced_preview_url", "canvadoc_document_id", "instfs_uuid"]
]

count = 0
File.open(OUT_FILE, "w") do |out|
  attachments.each do |att|
    users.each do |viewer|
      string_ids = R.rand < 0.3
      includes = include_sets[count % include_sets.size]
      only = (count % 17 == 0) ? ["names"] : []
      skip_perms = (count % 13 == 0)
      can_view_hidden = (count % 5 == 0) ? (count % 10 == 0) : nil

      AdheresToPolicy::Cache.clear
      RequestCache.clear
      host = host_for(FilesController, string_ids)
      host.instance_variable_set(:@current_user, viewer)
      opts = { include: includes, only:, skip_permission_checks: skip_perms }
      opts[:can_view_hidden_files] = can_view_hidden unless can_view_hidden.nil?

      begin
        value = host.attachment_json(Attachment.find(att.id), viewer, {}, opts)
      rescue NoMethodError => e
        # Rails itself raises on user_display_json(user, other_user) -> user_user_url
        next
      end
      json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
      args = {
        attachment: att.id,
        includes:,
        only:,
        skip_permission_checks: skip_perms,
        can_view_hidden_files: can_view_hidden
      }
      out.puts({ kind: "attachment", viewer: viewer&.id, string_ids:, args:, json: }.to_json)
      count += 1
    end
  end

  folders.each do |fol|
    users.each do |viewer|
      string_ids = R.rand < 0.3
      can_view_hidden = (count % 3 == 0) ? (count % 6 == 0) : nil

      AdheresToPolicy::Cache.clear
      RequestCache.clear
      host = host_for(FoldersController, string_ids)
      host.instance_variable_set(:@current_user, viewer)
      opts = {}
      opts[:can_view_hidden_files] = can_view_hidden unless can_view_hidden.nil?

      value = host.folder_json(Folder.find(fol.id), viewer, {}, opts)
      json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
      args = { folder: fol.id, can_view_hidden: }
      out.puts({ kind: "folder", viewer: viewer&.id, string_ids:, args:, json: }.to_json)
      count += 1
    end
  end
end
puts "recorded #{count} serializer cases to #{OUT_FILE}"
