#!/usr/bin/env ruby
# frozen_string_literal: true

# Sort every example from one stock run and three external runs of
# rust/scripts/parallel-specs.sh into the oracle buckets under rust/oracle/.
# An example with no result in a run (its file crashed or timed out) counts
# as errored there. Traffic of one external run goes to rust/oracle/traffic/.
#
# Usage: rust/scripts/classify.rb <stock-run> <ext-run> <ext-run> <ext-run> [--traffic <ext-run>]

require "json"
require "fileutils"

Dir.chdir(File.expand_path("../..", __dir__))
args = ARGV.dup
traffic_run = (i = args.index("--traffic")) && args.slice!(i, 2).last
abort "usage: classify.rb <stock-run> <ext-run> <ext-run> <ext-run> [--traffic <ext-run>]" unless args.size == 4
stock, *externals = args
OUT = ENV.fetch("ORACLE_OUT", "rust/oracle")

def first_line(text)
  text.to_s.lines.map(&:strip).find { |l| !l.empty? }.to_s[0, 300]
end

# id => [status, first failure line]; status is passed, failed, pending or missing
def load_run(run)
  dir = "rust/runs/#{run}"
  abort "no run at #{dir}" unless File.directory?(dir)
  queue = File.readlines("#{dir}/queue", chomp: true)
  examples = {}
  crashed = []
  queue.each do |file|
    json = "#{dir}/results/#{file.gsub("/", "__").delete_suffix(".rb")}.json"
    unless File.exist?(json)
      crashed << file
      next
    end
    data = JSON.parse(File.read(json))
    crashed << file if data["examples"].empty? && data.dig("summary", "errors_outside_of_examples_count").to_i.positive?
    data["examples"].each do |e|
      message = e.dig("exception", "message") && "#{e.dig("exception", "class")}: #{first_line(e.dig("exception", "message"))}"
      examples[e["id"].delete_prefix("./")] = [e["status"], message]
    end
  end
  [examples, crashed]
end

runs = [stock, *externals].to_h { |r| [r, load_run(r)] }
ids = runs.values.flat_map { |examples, _| examples.keys }.uniq.sort_by { |id| [id[/\A[^\[]+/], id[/\[.*/].scan(/\d+/).map(&:to_i)] }
crashed_files = runs.to_h { |r, (_, crashed)| [r, crashed] }

def status_of(run_examples, id)
  run_examples[id]&.first || "missing"
end

buckets = Hash.new { |h, k| h[k] = [] }
reasons = {}
table = ids.map do |id|
  stock_status = status_of(runs[stock][0], id)
  ext = externals.map { |r| status_of(runs[r][0], id) }
  bucket =
    if ext.all?("passed") then "check-suite"
    elsif stock_status == "pending" || ext.include?("pending") then "pending"
    elsif ext.include?("passed") then "excluded-flaky"
    elsif stock_status == "passed" then "excluded-in-process-only"
    else "excluded-broken-on-rails"
    end
  buckets[bucket] << id
  if bucket == "excluded-in-process-only"
    failing = externals.find { |r| runs[r][0].dig(id, 0) != "passed" }
    reasons[id] = runs[failing][0].dig(id, 1) || "no result: spec file crashed or timed out"
  end
  [id, stock_status, *ext, bucket]
end

FileUtils.mkdir_p(OUT)
%w[check-suite excluded-in-process-only excluded-broken-on-rails excluded-flaky].each do |bucket|
  File.write("#{OUT}/#{bucket}.txt", buckets[bucket].map { "#{_1}\n" }.join)
end
File.write("#{OUT}/excluded-in-process-only.tsv",
           buckets["excluded-in-process-only"].map { |id| "#{id}\t#{reasons[id].tr("\t", " ")}\n" }.join)
File.write("#{OUT}/examples.tsv",
           (["id\tstock\t#{externals.join("\t")}\tbucket"] + table.map { _1.join("\t") }).map { "#{_1}\n" }.join)

suite = ->(id) { id.start_with?("spec/selenium/") ? "selenium" : "api" }
puts "bucket\tselenium\tapi"
(%w[check-suite excluded-in-process-only excluded-broken-on-rails excluded-flaky pending]).each do |bucket|
  counts = buckets[bucket].group_by(&suite).transform_values(&:size)
  puts "#{bucket}\t#{counts["selenium"].to_i}\t#{counts["api"].to_i}"
end
crashed_files.each { |r, files| puts "#{r}: #{files.size} files without results: #{files.first(5).join(" ")}" if files.any? }
puts "\ntop in-process-only causes:"
reasons.values.map { |l| l.gsub(/\d+/, "N")[0, 140] }.tally.sort_by { -_2 }.first(10).each { |l, n| puts "#{n}\t#{l}" }

if traffic_run
  dir = "#{OUT}/traffic"
  FileUtils.rm_rf(dir)
  FileUtils.mkdir_p(dir)
  lines = Dir["rust/runs/#{traffic_run}/traffic/*.tsv"].sort.flat_map { File.readlines(_1) }
  lines.group_by { _1.split("\t")[1] }.each do |worker, rows|
    File.write("#{dir}/worker-#{worker}.tsv", "spec_file\tworker\tmethod\tpath\tstatus\tseconds\n" + rows.join)
  end
  puts "\ntraffic from #{traffic_run}: #{lines.size} requests"
end
