# frozen_string_literal: true

# Ruby half of check_diff.sh, run under `rails runner`.
#   ruby_check.rb <cases.json> <out.json>
# Cases are [{"name", "html"}]; writes [{"name", "issues", "errors"}], where
# errors lists the exceptions the checker reported and swallowed.

require "json"

cases = JSON.parse(File.read(ARGV.fetch(0)))
results = cases.map do |c|
  errors = []
  checker = Object.new.extend(Accessibility::Issue::ContentChecker)
  checker.define_singleton_method(:report_exception) { |e, _info, tag| errors << "#{tag}: #{e.class}: #{e.message}" }
  issues = checker.check_content_accessibility(c["html"])[:issues]
  { name: c["name"], issues: issues.map { |i| i.slice(:rule_id, :element, :path, :form) }, errors: }
end
File.write(ARGV.fetch(1), JSON.generate(results))
