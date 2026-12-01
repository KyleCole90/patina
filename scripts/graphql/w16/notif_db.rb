# frozen_string_literal: true
# Compares the two sides' rows after notif_diff.py.
require "json"
s = JSON.parse(ENV.fetch("NP_SETUP"))
rows = %w[rails rust].map do |side|
  u = User.find(s[side]["uid"])
  pols = NotificationPolicy.joins(:communication_channel).where(communication_channels: { user_id: u.id })
                           .order(:id).map { |p| [p.communication_channel.path_type, p.notification_id, p.frequency] }
  { prefs: u.preferences, policies: pols, n: pols.size }
end
puts(rows[0] == rows[1] ? "DB SAME (#{rows[0][:n]} policies, prefs #{rows[0][:prefs]})" : "DB DIFF\n#{rows[0]}\n#{rows[1]}")
