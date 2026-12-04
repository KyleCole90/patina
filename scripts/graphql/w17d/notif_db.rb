# frozen_string_literal: true
# Compares the two sides' rows after notif_diff.py.
require "json"
s = JSON.parse(ENV.fetch("W17D_SETUP"))
rows = %w[rails rust].map do |side|
  u = User.find(s[side]["uid"])
  pols = NotificationPolicy.joins(:communication_channel).where(communication_channels: { user_id: u.id })
                           .order(:id).map { |p| [p.communication_channel.path_type, p.notification_id, p.frequency, p.created_at == p.updated_at] }
  prefs = u.preferences.dup
  prefs[:read_notification_privacy_info] &&= "<time>"
  { prefs:, policies: pols, n: pols.size, touched: u.updated_at > u.created_at }
end
other = NotificationPolicy.where(communication_channel_id: s["other_cc"]).count
puts(rows[0] == rows[1] ? "DB SAME (#{rows[0][:n]} policies, prefs #{rows[0][:prefs]}, touched #{rows[0][:touched]})" : "DB DIFF\n#{rows[0]}\n#{rows[1]}")
puts "outsider channel policies: #{other}"
