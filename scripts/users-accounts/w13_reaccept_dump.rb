# frozen_string_literal: true
u = User.order(:id).last
puts({ accepted: u.preferences[:accepted_terms].present?, needs: Account.default.require_acceptance_of_terms?(u),
       raw: u.read_attribute_before_type_cast("preferences").to_s.gsub(/\d/, "N"), state: u.workflow_state }.to_json)
