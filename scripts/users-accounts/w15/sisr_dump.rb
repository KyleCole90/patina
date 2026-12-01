# frozen_string_literal: true
require "json"
require_relative "_changes"
t0 = Time.at(Setting.get("w14_marker", "0").to_f).utc
u = User.joins(:pseudonyms).where(pseudonyms: { sis_user_id: "12345" }).first
skip = %w[id created_at updated_at deleted_at uuid lti_id lti_context_id crypted_password password_salt persistence_token single_access_token perishable_token confirmation_code user_id pseudonym_id account_id root_account_id]
clean = ->(r) { r.attributes.except(*skip).merge("touched" => r.respond_to?(:updated_at) && r.updated_at && r.updated_at > t0, "deleted_at_nil" => (r.respond_to?(:deleted_at) ? r.deleted_at.nil? : nil)) }
puts({ changes: W14Changes.report,
       user: clean.call(u),
       ps: u.pseudonyms.order(:id).map { |p| clean.call(p).merge("pw" => p.valid_password?("password123"), "ps_id_link" => nil) },
       ccs: u.communication_channels.order(:id).map { |c| clean.call(c).merge("has_ps" => !c.pseudonym_id.nil?, "has_code" => c.confirmation_code.present?) },
       uaa: UserAccountAssociation.where(user_id: u.id).order(:account_id).map { |a| [a.account_id == Account.default.id, a.depth, a.updated_at > t0] },
       jobs: Delayed::Job.where("created_at > ?", t0).order(:id).map { |j| [j.tag, j.priority, j.strand, j.singleton, j.max_attempts, j.handler.gsub(/\d{3,}/, "N")] } }.to_json)
