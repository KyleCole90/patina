# frozen_string_literal: true
require_relative "_changes"
u = User.find_by(name: "New Person")
names = User.where(workflow_state: "creation_pending").order(:id).pluck(:name, :sortable_name, :short_name)
root_ids = ->(ids) { ids == [Account.default.id] ? "root" : ids }
puts({ changes: W14Changes.report, names:,
       user: u && u.attributes.except("id", "created_at", "updated_at", "uuid", "lti_id", "lti_context_id").merge(uuid: u.uuid.present?, lti: u.lti_id.present?, "root_account_ids" => root_ids.(u.root_account_ids)),
       ccs: u && u.communication_channels.map { |cc| cc.attributes.except("id", "user_id", "created_at", "updated_at", "confirmation_code", "confirmation_code_expires_at").merge("root_account_ids" => root_ids.(cc.root_account_ids), "code" => cc.confirmation_code&.length) },
       jobs: Delayed::Job.order(:id).map { |j| [j.tag, j.strand&.gsub(/\d+/, "N"), j.singleton&.gsub(/\d+/, "N")] } }.to_json)
