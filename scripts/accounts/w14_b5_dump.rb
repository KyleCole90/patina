# frozen_string_literal: true
require "json"
names = Account.pluck(:id, :name).to_h
puts({ accounts: Account.order(:name).map { |a| [a.name, names[a.parent_account_id], a.workflow_state] } }.to_json)
