# frozen_string_literal: true
require "json"
rows = User.order(:id).pluck(:name, :short_name, :sortable_name, :avatar_state, :avatar_image_url,
                             :reminder_time_for_due_dates, :reminder_time_for_grading)
puts rows.to_json
