# frozen_string_literal: true
skip = %w[id user_id account_id authentication_provider_id created_at updated_at uuid lti_id lti_context_id crypted_password password_salt persistence_token single_access_token perishable_token last_request_at]
rows = {
  users: User.order(:id).map { |u| u.attributes.except(*skip) },
  pseudonyms: Pseudonym.order(:id).map { |p| p.attributes.except(*skip).merge("pw_newpassword" => p.valid_password?("newpassword"), "pw_old" => p.valid_password?("asdfasdf"), "ap" => p.authentication_provider&.auth_type) },
  ccs: CommunicationChannel.order(:id).map { |c| c.attributes.slice("path", "position", "workflow_state") },
  jobs: Delayed::Job.count,
}
puts rows.to_json
