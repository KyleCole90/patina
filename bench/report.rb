#!/usr/bin/env ruby
# frozen_string_literal: true

# Turn one results dir from run.sh into summary.md (printed to stdout).
# A run is INVALID when any response was unexpected (k6 `unexpected` > 0) or
# it sent no requests; the whole protocol is INVALID when any run, or the
# probe, is.
#
# Usage: report.rb <results-dir>

require "json"

dir = ARGV.fetch(0)
smoke = File.exist?("#{dir}/SMOKE-NOT-A-MEASUREMENT")
endpoints = JSON.parse(File.read(File.expand_path("endpoints.json", __dir__)))["endpoints"].map { _1["name"] }

def median(xs) = xs.empty? ? nil : xs.sort[xs.size / 2]
def ms(x) = x.nil? ? "-" : format("%.1f", x)
def num(x, f = "%.1f") = x.nil? ? "-" : format(f, x)

cpu_windows = File.exist?("#{dir}/cpu-window.tsv") ? File.readlines("#{dir}/cpu-window.tsv", chomp: true) : []
cpu_windows = cpu_windows.to_h do |line|
  label, t0, t1, before, after = line.split("\t")
  secs = t1.to_f - t0.to_f
  cores = before.split.zip(after.split).map { |b, a| (a.to_i - b.to_i) / 1e6 / secs }
  [label, { server: cores[0], postgres: cores[1], redis: cores[2] }]
end

runs = Dir["#{dir}/vus*-*.json"].map do |path|
  label = File.basename(path, ".json")
  m = JSON.parse(File.read(path))["metrics"]
  vus, run = label.match(/\Avus(\d+)-(.+)\z/).captures
  reqs = m.dig("http_reqs", "values", "count").to_i
  unexpected = m.dig("unexpected", "values", "count").to_i
  per = endpoints.to_h { |e| [e, m.dig("http_req_duration{name:#{e}}", "values")] }

  cg = File.exist?("#{dir}/#{label}.cgroup.tsv") ? File.readlines("#{dir}/#{label}.cgroup.tsv", chomp: true).drop(1).map { _1.split("\t") } : []
  k6 = cg.select { _2 == "bench-k6" }
  k6_cores = (k6.size > 1) ? (k6.last[2].to_i - k6.first[2].to_i) / 1e6 / (k6.last[0].to_f - k6.first[0].to_f) : nil
  procs = File.exist?("#{dir}/#{label}.procs.tsv") ? File.readlines("#{dir}/#{label}.procs.tsv", chomp: true).drop(1).map { _1.split("\t", 4) } : []
  peak_rss = procs.group_by { _2 }.transform_values { |rows| rows.map { _3.to_i }.max } # pid => peak kB
  last_t = procs.map(&:first).max
  total_rss = procs.select { |t, *| t == last_t }.sum { _3.to_i }
  warnings = File.exist?("#{dir}/#{label}.k6.log") ? File.readlines("#{dir}/#{label}.k6.log").grep(/level=warn/).first(5) : []

  { label:, vus: vus.to_i, run:, warmup: run == "warmup", reqs:, unexpected:,
    rps: m.dig("http_reqs", "values", "rate"), dur: m.dig("http_req_duration", "values"), per:,
    valid: reqs.positive? && unexpected.zero?, cpu: cpu_windows[label] || {}, k6_cores:,
    procs: peak_rss.size, worker_rss_max: peak_rss.values.max, worker_rss_median: median(peak_rss.values),
    total_rss:, warnings: }
end.sort_by { [_1[:vus], _1[:warmup] ? 0 : 1, _1[:run]] }

probe_check = File.exist?("#{dir}/probe-check.txt") ? File.read("#{dir}/probe-check.txt") : "FAIL (no probe)"
probe_ok = probe_check.lines.last.to_s.start_with?("PASS")
startup = File.exist?("#{dir}/startup.json") ? JSON.parse(File.read("#{dir}/startup.json")) : {}
invalid = runs.reject { _1[:valid] }
reasons = invalid.map { "#{_1[:label]}: #{_1[:unexpected]} unexpected responses#{" (no requests)" if _1[:reqs].zero?}" }
reasons << "probe: #{probe_check.lines.last.strip}" unless probe_ok
reasons << "no runs" if runs.empty?

out = []
if smoke
  out << "# SMOKE TEST: NOT A MEASUREMENT"
  out << ""
  out << "These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them."
  out << ""
end
out << "# Bench results: #{File.basename(File.dirname(dir))} #{File.basename(dir)}"
out << ""
out << "**Verdict: #{reasons.empty? ? "VALID" : "INVALID"}**#{reasons.empty? ? "" : " (#{reasons.join("; ")})"}"
out << ""
out << "Startup: #{num(startup["startup_seconds"], "%.2f")} s from container start to the first good `#{startup["endpoint"]}` response."
out << "Probe: #{probe_check.lines.last.strip} (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv."
out << ""
out << "## Runs"
out << ""
out << "| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |"
out << "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"
runs.each do |r|
  out << "| #{r[:label]}#{" (warmup)" if r[:warmup]} | #{r[:reqs]} | #{num(r[:rps])} | #{ms(r[:dur]&.dig("med"))} | #{ms(r[:dur]&.dig("p(95)"))} | " \
         "#{ms(r[:dur]&.dig("p(99)"))} | #{r[:unexpected]} | #{num(r[:cpu][:server], "%.2f")} | #{num(r[:cpu][:postgres], "%.2f")} | " \
         "#{num(r[:cpu][:redis], "%.2f")} | #{num(r[:k6_cores], "%.2f")} | #{r[:procs]} | " \
         "#{num(r[:worker_rss_max]&./(1024.0), "%.0f")}, #{num(r[:worker_rss_median]&./(1024.0), "%.0f")} | #{num(r[:total_rss] / 1024.0, "%.0f")} | " \
         "#{r[:valid] ? "valid" : "INVALID"} |"
end
out << ""
out << "k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace."
out << ""

measured = runs.reject { _1[:warmup] }
out << "## Per level (median of measured runs, range in brackets)"
out << ""
out << "| users | runs | req/s | p50 ms | p95 ms | p99 ms |"
out << "|---:|---:|---|---|---|---|"
measured.group_by { _1[:vus] }.each do |vus, rs|
  cell = lambda do |vals, f = "%.1f"|
    vals = vals.compact
    vals.empty? ? "-" : "#{format(f, median(vals))} [#{format(f, vals.min)}-#{format(f, vals.max)}]"
  end
  out << "| #{vus} | #{rs.size} | #{cell.call(rs.map { _1[:rps] })} | #{cell.call(rs.map { _1[:dur]&.dig("med") })} | " \
         "#{cell.call(rs.map { _1[:dur]&.dig("p(95)") })} | #{cell.call(rs.map { _1[:dur]&.dig("p(99)") })} |"
end
out << ""

out << "## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)"
out << ""
levels = measured.map { _1[:vus] }.uniq
out << "| endpoint | #{levels.map { "#{_1} users" }.join(" | ")} |"
out << "|---|#{levels.map { "---" }.join("|")}|"
endpoints.each do |e|
  cells = levels.map do |vus|
    vals = measured.select { _1[:vus] == vus }.map { _1[:per][e] }.compact
    next "-" if vals.empty?

    "#{ms(median(vals.map { _1["med"] }))} / #{ms(median(vals.map { _1["p(95)"] }))} / #{ms(median(vals.map { _1["p(99)"] }))}, #{vals.sum { _1["count"].to_i }}"
  end
  out << "| #{e} | #{cells.join(" | ")} |"
end

bad = runs.select { _1[:warnings].any? }
unless bad.empty?
  out << ""
  out << "## First unexpected responses"
  out << ""
  bad.each { |r| r[:warnings].each { |w| out << "- #{r[:label]}: #{w[/msg="([^"]*)"/, 1] || w.strip}" } }
end
puts out
