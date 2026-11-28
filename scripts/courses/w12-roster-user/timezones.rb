# frozen_string_literal: true
# regenerates crates/web/src/routes/courses/timezones.json (roster_user ENV.TIMEZONES)
puts I18nTimeZone.all.map { |tz| { name: tz.name, name_with_hour_offset: tz.to_s } }.to_json
