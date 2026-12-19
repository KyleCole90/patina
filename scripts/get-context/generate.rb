# Lists the Rails actions that run ApplicationController#get_context, the
# `@context` that `set_response_headers` logs in x-canvas-meta (t=, i=).
#
#   bin/rails runner rust/scripts/get-context/generate.rb > rust/docs/get-context.tsv
#
# An action runs it when a before_action that applies to it is (or calls)
# get_context / require_context, or when the action's own body calls one.
# Output: controller TAB action, sorted.
require "set"

CALLS = /\b(get_context|require_context|require_context_with_permission)\b|@context\s*=[^=]/

# The text of a method's definition: its source file from the def line to
# the next line indented as far as the def ("end").
def method_text(klass, name)
  m = klass.instance_method(name)
  file, line = m.source_location
  return "" unless file && File.exist?(file)

  lines = File.readlines(file)
  start = line - 1
  indent = lines[start][/\A\s*/].size
  out = [lines[start]]
  lines[(start + 1)..].each do |l|
    out << l
    break if l.strip == "end" && l[/\A\s*/].size == indent
  end
  out.join
rescue NameError
  ""
end

def calls_get_context?(klass, name, seen = Set.new)
  return true if %i[get_context require_context].include?(name)
  return false if seen.include?(name)

  seen << name
  text = method_text(klass, name)
  return true if text.match?(CALLS)

  false
end

def applies?(callback, controller)
  ifs = Array(callback.instance_variable_get(:@if))
  unlesses = Array(callback.instance_variable_get(:@unless))
  # `only:` / `except:` are ActionFilters; procs and symbols read request
  # state, so assume they let the callback run
  action_filter = ->(c) { c.class.name.to_s.end_with?("ActionFilter") }
  ifs.all? { |c| !action_filter.call(c) || c.match?(controller) } &&
    unlesses.none? { |c| action_filter.call(c) && c.match?(controller) }
end

rows = Set.new
Rails.application.routes.routes.each do |r|
  ctrl = r.defaults[:controller]
  action = r.defaults[:action]
  next unless ctrl && action

  klass = begin
    "#{ctrl.camelize}Controller".constantize
  rescue NameError
    next
  end
  next unless klass < ApplicationController

  controller = klass.new
  controller.instance_variable_set(:@_action_name, action.to_s)
  before = klass._process_action_callbacks.select { |cb| cb.kind == :before && cb.filter.is_a?(Symbol) }
  via_filter = before.any? { |cb| applies?(cb, controller) && calls_get_context?(klass, cb.filter) }
  via_action = klass.method_defined?(action) && method_text(klass, action.to_sym).match?(CALLS)
  rows << [ctrl, action] if via_filter || via_action
end

puts "controller\taction"
rows.sort.each { |c, a| puts "#{c}\t#{a}" }
