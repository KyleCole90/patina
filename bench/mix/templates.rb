#!/usr/bin/env ruby
# frozen_string_literal: true

# Normalize the green external run's request log (rust/oracle/traffic/) into
# route templates and count them, keeping only requests made by spec files
# that have at least one check-suite example (only those routes get ported).
# Numeric, uuid and hex path segments become :id; the query string is dropped.
#
# Usage: rust/bench/mix/templates.rb > rust/bench/mix/templates.tsv

Dir.chdir(File.expand_path("../../..", __dir__))

suite_files = File.readlines("rust/oracle/check-suite.txt", chomp: true).to_h { [_1[/\A[^\[]+/], true] }

def template(path)
  path.split("?").first.split("/").map do |seg|
    case seg
    when /\A\d+\z/, /\A\d+~\d+\z/, /\A[0-9a-f]{8}-[0-9a-f-]{27}\z/i, /\A[0-9a-f]{20,}\z/i then ":id"
    when /\Asis_[a-z_]+_id:/, /\Alti_[a-z_]+:/ then ":id"
    else seg
    end
  end.join("/").then { _1.empty? ? "/" : _1 }
end

counts = Hash.new { |h, k| h[k] = { n: 0, ok: 0, files: {}, secs: 0.0 } }
Dir["rust/oracle/traffic/*.tsv"].each do |f|
  File.foreach(f).drop(1).each do |line|
    file, _worker, method, path, status, secs = line.chomp.split("\t")
    next unless suite_files[file]
    c = counts["#{method}\t#{template(path)}"]
    c[:n] += 1
    c[:ok] += 1 if status.to_i < 400
    c[:files][file] = true
    c[:secs] += secs.to_f
  end
end

puts "count\tok\tspec_files\tmean_ms\tmethod\ttemplate"
counts.sort_by { -_2[:n] }.each do |key, c|
  puts [c[:n], c[:ok], c[:files].size, (c[:secs] * 1000 / c[:n]).round, key].join("\t")
end
