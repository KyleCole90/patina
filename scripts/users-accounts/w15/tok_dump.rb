# frozen_string_literal: true
require "json"
puts(AccessToken.order(:id).pluck(:purpose, :workflow_state).to_json)
