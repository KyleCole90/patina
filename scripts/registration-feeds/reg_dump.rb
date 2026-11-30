# frozen_string_literal: true
require "json"
VOL = %w[id user_id account_id pseudonym_id communication_channel_id root_account_id created_at updated_at uuid lti_id crypted_password password_salt
         persistence_token single_access_token perishable_token confirmation_code crypted_token token_salt last_request_at current_login_at
         last_login_at current_login_ip last_login_ip confirmation_code_expires_at].freeze
def row(r) = r.attributes.to_h { |k, v| [k, VOL.include?(k) ? (v.nil? ? nil : "X") : v] }
users = User.where(name: ["Reg One", "Reg Two", "Reg Three", "Reg Four"]).order(:name).map do |u|
  { user: row(u).merge("preferences" => u.preferences.except(:accepted_terms).merge(terms: u.preferences.key?(:accepted_terms)).to_json),
    pw_ok: u.pseudonyms.map { |p| p.valid_password?("asdfasdf") },
    pseudonyms: u.pseudonyms.order(:id).map { |p| row(p).merge("cc" => p.communication_channel&.path) },
    ccs: u.communication_channels.order(:id).map { |c| row(c).merge("ps" => c.pseudonym&.unique_id) },
    uaa: u.user_account_associations.order(:id).map { |a| row(a) },
    spt: SessionPersistenceToken.where(pseudonym_id: u.pseudonyms.select(:id)).map { |t| row(t) } }
end
puts({ users:, jobs: Delayed::Job.where("tag NOT LIKE ?", "%page_view%").order(:id).map { |j| [j.tag, j.strand, j.singleton&.gsub(/\d+/, "N"), j.max_attempts, j.priority] }, messages: Message.order(:id).pluck(:notification_name, :to) }.to_json)
