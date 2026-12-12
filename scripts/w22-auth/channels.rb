# frozen_string_literal: true

user_p.update!(sis_user_id: "space id")
other, = make_user(root, "Other User")
limited, limited_p = make_user(root, "At Limit")
100.times { |i| limited.communication_channels.create!(path: "cc#{i}@example.org", path_type: "email") }
user.communication_channels.first.update_columns(bounce_count: 1, last_bounce_at: Time.utc(2026, 3, 1))
sa_admin.update!(time_zone: "America/Denver")
ids.merge!(user: user.id, other: other.id, ban_p: ban.pseudonyms.first.id, limit_p: limited_p.id)
