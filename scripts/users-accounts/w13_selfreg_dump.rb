# frozen_string_literal: true
skip = %w[id created_at updated_at uuid lti_id lti_context_id crypted_password password_salt persistence_token single_access_token perishable_token user_id account_id confirmation_code last_request_at current_login_at last_login_at current_login_ip root_account_id root_account_ids authentication_provider_id confirmation_code_expires_at]
puts({ users: User.order(:id).map { |u| u.attributes.except(*skip).merge("preferences" => u.preferences.transform_values { |v| v.is_a?(Time) ? "T" : v }) },
       pseudonyms: Pseudonym.order(:id).map { |p| p.attributes.except(*skip) },
       ccs: CommunicationChannel.order(:id).map { |c| c.attributes.except(*skip) },
       assoc: UserAccountAssociation.count, jobs: Delayed::Job.order(:id).map(&:tag), msgs: Message.count }.to_json)
