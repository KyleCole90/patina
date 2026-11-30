# frozen_string_literal: true
# Shared by the version checks: a version's yaml with ids named by fixture key
# and times masked, both parsed (what Rails reads back) and as raw text.
require "json"
def norm_value(v, names)
  case v
  when Hash then v.to_h { |k, x| [k, norm_value(x, names)] }
  when Array then v.map { |x| norm_value(x, names) }
  when Integer then names.fetch(v, v)
  when Time, ActiveSupport::TimeWithZone, DateTime then "<T>"
  else v
  end
end

def norm_version(yaml, names)
  parsed = norm_value(YAML.unsafe_load(yaml), names)
  raw = yaml.gsub(/\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z/, "<T>")
            .gsub(/^(\s*\w+: )(\d+)$/) { "#{$1}#{names.fetch($2.to_i, $2)}" }
            .gsub(/[&*]\d+/, "&N")
  { parsed: parsed.inspect, raw: }
end
