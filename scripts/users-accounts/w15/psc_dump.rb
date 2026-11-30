# frozen_string_literal: true
require "json"
puts({ ps: Pseudonym.order(:id).map { |p| [p.user.name, p.unique_id, p.workflow_state, p.password_auto_generated, p.valid_password?("qwertyui1"), p.sis_user_id, p.account_id == Account.default.id] },
       uaa: UserAccountAssociation.order(:user_id, :account_id).pluck(:depth) }.to_json)
