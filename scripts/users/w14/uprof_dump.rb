# frozen_string_literal: true
puts User.order(:id).pluck(:name, :time_zone, :locale, :browser_locale).to_json
