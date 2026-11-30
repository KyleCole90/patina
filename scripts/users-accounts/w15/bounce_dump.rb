# frozen_string_literal: true
require "json"
puts(User.order(:id).map { |u| [u.name, u.read_attribute_before_type_cast("preferences")] }.to_json)
