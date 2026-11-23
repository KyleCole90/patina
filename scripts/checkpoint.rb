#!/usr/bin/env ruby
# frozen_string_literal: true

# Compare an external run and a rust run of parallel-specs.sh over the check
# suite: pass counts, examples failing in one mode or both, what the Rust
# server served, and which examples sent no request Rust proxied to Rails.
# Requests are matched to examples by the log's `example=` field (the
# harness's X-Canvas-Test-Example header). Runs from before that header
# fall back to time windows on the same worker (examples/*.tsv against
# rust-n.log), where requests between examples match none.
#
# Usage: rust/scripts/checkpoint.rb <external-run> <rust-run> [--ids <dir>]
#   --ids writes rust-only.txt, both.txt, external-only.txt there

require "json"
require "time"

Dir.chdir(File.expand_path("../..", __dir__))
args = ARGV.dup
ids_dir = (i = args.index("--ids")) && args.slice!(i, 2).last
abort "usage: checkpoint.rb <external-run> <rust-run> [--ids <dir>]" unless args.size == 2
ext_run, rust_run = args
suite = File.readlines("rust/oracle/check-suite.txt", chomp: true)

def first_line(text)
  text.to_s.lines.map(&:strip).find { |l| !l.empty? }.to_s[0, 240]
end

# id => [status, first failure line]; ids with no result are absent
def load_run(run)
  Dir["rust/runs/#{run}/results/*.json"].each_with_object({}) do |json, h|
    JSON.parse(File.read(json))["examples"].each do |e|
      msg = e.dig("exception", "message") && "#{e.dig("exception", "class")}: #{first_line(e.dig("exception", "message"))}"
      h[e["id"].delete_prefix("./")] = [e["status"], msg]
    end
  end
end

ext = load_run(ext_run)
rust = load_run(rust_run)
kind = ->(id) { id.start_with?("spec/selenium/") ? "selenium" : "api" }
passed = ->(run, id) { run.dig(id, 0) == "passed" }
fail_line = ->(run, id) { run.dig(id, 1) || (run[id] ? run[id][0] : "no result: file crashed or timed out") }

puts "## pass counts (of #{suite.size})"
puts "run\tselenium\tapi\ttotal"
{ "external" => ext, "rust" => rust }.each do |name, run|
  c = suite.select { passed.(run, _1) }.group_by(&kind).transform_values(&:size)
  puts "#{name}\t#{c["selenium"].to_i}/#{suite.count { kind.(_1) == "selenium" }}\t#{c["api"].to_i}/#{suite.count { kind.(_1) == "api" }}\t#{c.values.sum}"
end

rust_only = suite.select { passed.(ext, _1) && !passed.(rust, _1) }
ext_only = suite.select { !passed.(ext, _1) && passed.(rust, _1) }
both = suite.select { !passed.(ext, _1) && !passed.(rust, _1) }
puts "\nrust-only failures: #{rust_only.size}, both: #{both.size}, external-only: #{ext_only.size}"
if ids_dir
  { "rust-only" => rust_only, "both" => both, "external-only" => ext_only }.each do |name, ids|
    File.write("#{ids_dir}/#{name}.txt", ids.map { "#{_1}\n" }.join)
  end
end

# Rust log: [time, worker, served (rust|proxy|fallback), method, path, status or reason, example id]
LINE = /^(\S+Z)\s.*?(served="(rust|proxy)"|fallback="([^"]*)") method=(\S+) path="([^"]*)"(?: status=(\d+))?(?: example="([^"]*)")?/
requests = Dir["rust/runs/#{rust_run}/rust-*.log"].flat_map do |log|
  worker = log[/rust-(\d+)\.log/, 1]
  File.foreach(log).filter_map do |l|
    m = LINE.match(l.gsub(/\e\[[0-9;]*m/, "").delete("\r")) or next
    next if m[6] == "/health_check"

    [Time.iso8601(m[1]).to_f, worker, m[3] || "fallback", m[5], m[6], m[7] || m[4], m[8]]
  end
end
by_worker = requests.group_by { _1[1] }.transform_values { |rs| rs.sort_by(&:first) }
by_example = requests.any? { _1[6] } && requests.group_by { _1[6] }

worker_of = File.readlines("rust/runs/#{rust_run}/times.tsv", chomp: true).to_h { |l| l.split("\t").first(2) }
per_example = {}
Dir["rust/runs/#{rust_run}/examples/*.tsv"].each do |tsv|
  File.foreach(tsv, chomp: true) do |l|
    id, t0, t1 = l.split("\t")
    next per_example[id] = by_example.fetch(id, []) if by_example

    rs = by_worker.fetch(worker_of[id[/\A[^\[]+/]], [])
    lo = rs.bsearch_index { _1[0] >= t0.to_f } || rs.size
    hi = rs.bsearch_index { _1[0] > t1.to_f } || rs.size
    per_example[id] = rs[lo...hi]
  end
end

norm = ->(path) { path.gsub(%r{/\d+(?=/|\z)}, "/:id") }
show = ->(rs) { rs.map { "#{_1[2]} #{_1[3]} #{norm.(_1[4])} #{_1[5]}" }.tally.map { |r, n| n > 1 ? "#{r} x#{n}" : r }.join("; ") }

puts "\n## rust-only failures by cause"
rust_only.group_by { fail_line.(rust, _1).gsub(/\d+/, "N")[0, 160] }.sort_by { -_2.size }.each do |cause, ids|
  puts "#{ids.size}\t#{cause}"
  ids.each do |id|
    on_rust = (per_example[id] || []).reject { _1[2] == "proxy" }
    puts "\t#{id}\t#{on_rust.empty? ? "-" : show.(on_rust)}"
  end
end

puts "\n## failing in both modes"
both.group_by { fail_line.(ext, _1).gsub(/\d+/, "N")[0, 160] }.sort_by { -_2.size }.each do |cause, ids|
  puts "#{ids.size}\t#{cause}"
  ids.each { puts "\t#{_1}\trust: #{fail_line.(rust, _1)[0, 160]}" }
end

puts "\n## failing only in external"
ext_only.each { puts "#{_1}\t#{fail_line.(ext, _1)[0, 160]}" }

puts "\n## requests (health checks excluded)"
puts requests.map { _1[2] }.tally.map { "#{_1}\t#{_2}" }
puts "\nrust-served routes:"
requests.select { _1[2] == "rust" }.map { "#{_1[3]} #{norm.(_1[4])}" }.tally.sort_by { -_2 }.first(15).each { puts "#{_2}\t#{_1}" }
puts "\ntop fallback reasons:"
requests.select { _1[2] == "fallback" }.map { "#{_1[5]} (#{_1[3]} #{norm.(_1[4])})" }.tally.sort_by { -_2 }.first(10).each { puts "#{_2}\t#{_1}" }

puts "\n## examples by what served them"
seen = suite.select { per_example.key?(_1) }
groups = seen.group_by do |id|
  rs = per_example[id]
  if rs.empty? then "no request seen"
  elsif rs.none? { _1[2] == "proxy" } then "only Rust"
  elsif rs.any? { _1[2] == "rust" } then "Rust and proxy"
  else "proxy only"
  end
end
puts "examples recorded: #{seen.size} of #{suite.size}"
groups.sort_by { -_2.size }.each do |g, ids|
  puts "#{g}\t#{ids.size}\t(selenium #{ids.count { kind.(_1) == "selenium" }}, api #{ids.count { kind.(_1) == "api" }})"
end
["only Rust", "no request seen"].each do |g|
  puts "#{g}, top files:"
  groups.fetch(g, []).group_by { _1[/\A[^\[]+/] }.sort_by { -_2.size }.first(8).each { |f, ids| puts "\t#{ids.size}\t#{f}" }
end
