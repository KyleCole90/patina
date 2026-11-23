# Join traffic with recognized routes; write per-action and per-controller tables.
require "set"; require_relative "groups"
suite = File.readlines("#{W}/suite_files.tsv", chomp: true).to_h { |l| f, n = l.split("\t"); [f, n.to_i] }
rec = {}
File.foreach("#{W}/recognized.tsv", chomp: true) { |l| m, p, t, c, a = l.split("\t"); rec[[m, p]] = [t, c, a] }
acts = Hash.new { |h, k| h[k] = { n: 0, files: Set.new, status: Hash.new(0) } }
file_actions = Hash.new { |h, k| h[k] = Hash.new(0) }
File.foreach("#{W}/traffic.tsv", chomp: true) do |l|
  f, _w, m, path, st, _s = l.split("\t")
  next unless suite.key?(f)
  t, c, a = rec.fetch([m, path.sub(/\?.*/, "")])
  key = c == "-" ? [m, path.sub(/\?.*/, "").gsub(%r{(?<=/)\d+(?=/|$)}, ":id"), "UNROUTED", "-"] : [m, t, c, a]
  acts[key][:n] += 1; acts[key][:files] << f; acts[key][:status][st] += 1
  file_actions[f][key] += 1
end
File.open("#{W}/actions.tsv", "w") do |o|
  o.puts %w[method path controller action requests spec_files statuses].join("\t")
  acts.sort_by { |k, v| [-v[:n], k] }.each do |(m, t, c, a), v|
    o.puts [m, t, c, a, v[:n], v[:files].size, v[:status].sort_by { -_2 }.map { "#{_1}:#{_2}" }.join(",")].join("\t")
  end
end
Marshal.dump(file_actions.transform_values { _1.to_h }, File.open("#{W}/file_actions.bin", "wb"))
ctrl = Hash.new { |h, k| h[k] = { n: 0, acts: 0, files: Set.new } }
acts.each { |(m, t, c, a), v| ctrl[c][:n] += v[:n]; ctrl[c][:acts] += 1; ctrl[c][:files].merge(v[:files]) }
ctrl.sort_by { -_2[:n] }.each { |c, v| puts [c, v[:n], v[:acts], v[:files].size].join("\t") }
