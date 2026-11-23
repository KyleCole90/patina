#!/usr/bin/env ruby
# frozen_string_literal: true

# Check a probe.tsv on its own and, given a reference probe.tsv from an
# earlier run (Rails), against it. Fails on:
#   - a bad response to the endpoint's own role (wrong status, empty body,
#     GraphQL errors; see k6/lib.js badResponse),
#   - any 200 with an empty body,
#   - versus the reference: a different status, or a 200 body outside
#     0.5x-2x the reference size (the same work gives a similar body).
# Prints one line per problem, then PASS or FAIL as the last line.
#
# Usage: compare-probe.rb <probe.tsv> [<reference probe.tsv>]

def load(path)
  File.readlines(path, chomp: true).drop(1).to_h do |line|
    endpoint, role, kind, status, bytes, problem = line.split("\t")
    [[endpoint, role], { kind:, status: status.to_i, bytes: bytes.to_i, problem: }]
  end
end

probe = load(ARGV[0])
reference = ARGV[1].to_s.empty? ? nil : load(ARGV[1])
problems = []

probe.each do |(endpoint, role), row|
  problems << "#{endpoint} as #{role}: #{row[:problem]}" if row[:problem] != "-"
  problems << "#{endpoint} as #{role}: 200 with an empty body" if row[:status] == 200 && row[:bytes].zero?
  next unless reference

  ref = reference[[endpoint, role]]
  if ref.nil?
    problems << "#{endpoint} as #{role}: not in the reference probe"
  elsif ref[:status] != row[:status]
    problems << "#{endpoint} as #{role}: status #{row[:status]}, reference #{ref[:status]}"
  elsif row[:status] == 200 && ref[:bytes].positive? && !(0.5..2.0).cover?(row[:bytes].fdiv(ref[:bytes]))
    problems << "#{endpoint} as #{role}: #{row[:bytes]} bytes, reference #{ref[:bytes]}"
  end
end
(reference.keys - probe.keys).each { |e, r| problems << "#{e} as #{r}: missing from this probe" } if reference

puts problems
puts "reference: #{ARGV[1].to_s.empty? ? "none (this run can serve as one)" : ARGV[1]}"
puts problems.empty? ? "PASS (#{probe.size} requests)" : "FAIL (#{problems.size} problems in #{probe.size} requests)"
