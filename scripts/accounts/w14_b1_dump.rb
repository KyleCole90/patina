# frozen_string_literal: true
require "json"
puts({ accounts: Account.order(:id).pluck(:name, :allowed_services),
       notifications: AccountNotification.count }.to_json)
