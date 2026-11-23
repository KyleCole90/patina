require_relative "groups"
require "set"
d = Marshal.load(File.binread("#{W}/analysis.bin")); suite, fg = d[:suite], d[:file_groups]
cum = ->(done) { fg.sum { |f, s| s.subset?(done) ? suite[f].to_i : 0 } }
done = Set[]; out = []
first = %w[chrome feature-flags grading-config dev-keys accessibility]
first.each { done << _1; out << [_1, cum[done]] }
rest = d[:rows].keys - done.to_a
until rest.empty?
  g = rest.max_by { [cum[done | [_1]], -d[:rows][_1][:total]] }; rest.delete(g); done << g; out << [g, cum[done]]
end
out.each_with_index { |(g, c), i| puts "#{i + 1}\t#{g}\t#{c}\t#{(100.0 * c / 13376).round(1)}" }
