# frozen_string_literal: true

# Writes the differential cases as [{"name", "html"}] to ARGV[0]:
# every selenium accessibility fixture, every literal HTML string in the
# rule specs, and edge_cases.json.
require "json"
require "prism"

root = File.expand_path("../../..", __dir__)
cases = Dir[File.join(root, "spec/selenium/accessibility_checker/html/**/*.html")].sort.map do |f|
  { name: f.delete_prefix("#{root}/"), html: File.read(f) }
end

seen = {}
Dir[File.join(root, "spec/models/accessibility/rules/*_spec.rb")].sort.each do |f|
  strings = []
  visit = lambda do |node|
    strings << node.unescaped if node.is_a?(Prism::StringNode)
    node.compact_child_nodes.each { |n| visit.call(n) }
  end
  visit.call(Prism.parse_file(f).value)
  strings.select { |s| s.include?("<") && s.include?(">") }.each_with_index do |s, i|
    next if seen[s]

    seen[s] = true
    cases << { name: "#{File.basename(f)}##{i}", html: s }
  end
end

JSON.parse(File.read(File.join(__dir__, "edge_cases.json"))).each_with_index do |html, i|
  cases << { name: "edge_cases.json##{i}", html: }
end
File.write(ARGV.fetch(0), JSON.generate(cases))
