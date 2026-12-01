# frozen_string_literal: true
require_relative "../common_verify"
fx = JSON.parse(ENV.fetch("FIXTURES"))
blocks = ->(raw) { raw.gsub(/ !ruby\/object:ActiveSupport::TimeZone\n\s+name: Etc\/UTC\n/, "\n").lines.slice_before { |l| l =~ /^\S/ }.map(&:join).sort }
state = fx.to_h do |side, ids|
  names = ids.to_h { |k, v| [v, "<#{k}>"] }
  names[Account.default.id] = "<root>"
  rows = LearningOutcomeResult.where(context_type: "Course", context_id: ids["course"]).order(:user_id).to_a
  ContentTag.where(context_type: "Course", context_id: ids["course"], tag_type: "learning_outcome").order(:id).each_with_index { |t, i| names[t.id] ||= "<tag#{i}>" }
  LiveAssessments::Submission.where(assessment_id: ids["assessment"]).order(:user_id).each_with_index { |s, i| names[s.id] ||= "<sub#{i}>" }
  rows.each_with_index { |r, i| names[r.id] ||= "<lor#{i}>" }
  [side, rows.map { |r| [names[r.user_id], r.versions.reorder(:number).map { |v| n = norm_version(v.yaml.gsub(/user_uuid: \S+/, "user_uuid: U").gsub(/context_code: course_\d+/, "context_code: C"), names); [v.number, n[:parsed], blocks.call(n[:raw])] }] }]
end
parsed = state.transform_values { |rs| rs.map { |u, vs| [u, vs.map { |n, p, _| [n, p] }] } }
sorted = state.transform_values { |rs| rs.map { |u, vs| [u, vs.map { |n, _, b| [n, b] }] } }
puts "PARSED_#{parsed["rails"] == parsed["rust"] ? "SAME" : "DIFF"}"
puts "RAW_SORTED_#{sorted["rails"] == sorted["rust"] ? "SAME" : "DIFF"}"
puts JSON.pretty_generate(parsed) unless parsed["rails"] == parsed["rust"]
puts(parsed["rails"] == parsed["rust"] && sorted["rails"] == sorted["rust"] ? "STATE_OK" : "STATE_DIFF")
