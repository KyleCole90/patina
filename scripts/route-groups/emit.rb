require "set"; require_relative "groups"
d = Marshal.load(File.binread("#{W}/analysis.bin")); suite = d[:suite]
fa = Marshal.load(File.binread("#{W}/file_actions.bin"))
ex = Hash.new { |h, k| h[k] = Set.new }
fa.each { |f, h| h.each_key { ex[_1] << f } }
out = "#{ROOT}/rust/docs"
File.open("#{out}/route-actions.tsv", "w") do |o|
  o.puts %w[method path controller_action group kind requests spec_files suite_examples statuses].join("\t")
  File.readlines("#{W}/actions.tsv", chomp: true).drop(1).each do |l|
    m, t, c, a, n, nf, st = l.split("\t")
    kind = c == "UNROUTED" ? "unrouted" : c == "graphql" ? "graphql" : t.start_with?("/api/") ? "api" : "html"
    files = ex[[m, t, c, a]]
    o.puts [m, t, c == "UNROUTED" ? "-" : "#{c}##{a}", group_of(c, a), kind, n, nf, files.sum { suite[_1].to_i }, st].join("\t")
  end
end
prim = d[:primary].flat_map { |g, fs| fs.map { [_1, g] } }.to_h
File.open("#{out}/route-spec-files.tsv", "w") do |o|
  o.puts %w[spec_file suite_examples primary_group groups].join("\t")
  suite.sort.each { |f, n| gs = d[:file_groups][f]; o.puts [f, n, prim[f] || "none", gs ? gs.to_a.sort.join(",") : "none (no server traffic)"].join("\t") }
end
d[:rows].each do |g, r|
  pf = d[:primary][g] || []
  puts "## #{g}: ctrls=#{r[:ctrls].sort.join(",")}"
  puts "  tables=#{r[:tables].first(8).join(",")}  views(#{r[:views].size})=#{r[:views].first(8).join(",")}"
  puts "  primary=#{pf.size} files/#{pf.sum { suite[_1].to_i }} ex: #{pf.sort_by { -suite[_1].to_i }.first(3).join(",")}"
end
