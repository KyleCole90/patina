# frozen_string_literal: true
# Shared by the version checks: a version's yaml with ids named by fixture key
# and times masked, both parsed (what Rails reads back) and as raw text.
require "json"
# values each twin gets at random
RANDOM_KEYS = %w[lti_context_id uuid].freeze
def norm_value(v, names)
  case v
  when Hash then v.to_h { |k, x| [k, RANDOM_KEYS.include?(k.to_s) ? "<random>" : norm_value(x, names)] }.sort_by { |k, _| k.to_s }.to_h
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
            .gsub(/^(\s*(?:#{RANDOM_KEYS.join("|")}): ).*$/) { "#{$1}<random>" }
  { parsed: parsed.inspect, raw: }
end
