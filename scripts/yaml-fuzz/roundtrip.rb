# Round-trip check for YAML a replay left in the DB (probe.py YAML_DUMP=file):
# Rails must load every row, and Psych must write the loaded value back to the
# same bytes. Run with `rails runner roundtrip.rb dump.jsonl [report.txt]`.
require "json"

stats = Hash.new { |h, k| h[k] = Hash.new(0) }
bad = []
File.foreach(ARGV[0]) do |line|
  r = JSON.parse(line)
  key = "#{r["side"]} #{r["table"]}.#{r["col"]}"
  stats[key][:rows] += 1
  begin
    v = YAML.unsafe_load(r["y"])
  rescue Exception => e # rubocop:disable Lint/RescueException
    stats[key][:load_error] += 1
    bad << "#{key} #{r["case"]} LOAD #{e.class}: #{e.message[0, 200]}\n  #{r["y"][0, 400].inspect}"
    next
  end
  out = YAML.dump(v)
  next if out == r["y"]

  stats[key][:redump_diff] += 1
  i = out.each_char.zip(r["y"].each_char).index { |a, b| a != b } || [out.size, r["y"].size].min
  bad << "#{key} #{r["case"]} REDUMP at #{i}\n  stored: #{r["y"][[i - 120, 0].max, 240].inspect}\n  psych:  #{out[[i - 120, 0].max, 240].inspect}"
end
report = stats.sort.map { |k, s| format("%-60s rows %5d load_error %3d redump_diff %3d", k, s[:rows], s[:load_error], s[:redump_diff]) }
report << "TOTAL #{stats.values.sum { |s| s[:rows] }} rows, #{stats.values.sum { |s| s[:load_error] }} load errors, " \
          "#{stats.values.sum { |s| s[:redump_diff] }} redump diffs"
File.write(ARGV[1], (report + [""] + bad).join("\n")) if ARGV[1]
puts report
