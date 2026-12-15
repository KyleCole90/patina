# frozen_string_literal: true
# regenerates crates/web/src/routes/courses/timezones.json (roster_user ENV.TIMEZONES)
puts I18nTimeZone.all.map(&:name).to_json
