# frozen_string_literal: true

# Differential corpus for canvas-core::yaml: what Canvas's Psych (with the
# ~safe_yaml.rb permitted classes) does with each input. Input: a JSON list
# of {source, yaml} (real rows from the slot DBs plus the cases below). For
# each, records the decoded value (describe_yaml), its ActiveSupport JSON, and
# Psych.dump of the value; or the exception class and message.
#
#   docker compose run --rm -T -e RAILS_ENV=test -e DISABLE_SPRING=1 \
#     -e CANVAS_DATABASE_TEST=canvas_test_3 web bundle exec rails runner \
#     rust/crates/core/fixtures/psych_diff.rb IN.json OUT.json

require "json"
load File.expand_path("describe_yaml.rb", __dir__)

Time.zone = "America/Denver"
twz_denver = Time.zone.local(2025, 6, 15, 10, 20, 30)
Time.zone = "UTC"
twz_utc = Time.zone.local(2025, 1, 15, 12, 34, 56.5r)

dumped = {
  "twz_utc" => twz_utc,
  "twz_denver" => twz_denver,
  "twz_in_hash" => { a: twz_utc, "b" => [twz_denver] },
  "safe_buffer" => ActiveSupport::SafeBuffer.new("<b>hi</b>"),
  "hwia_nested" => { "a" => { "b" => [1, { "c" => :d }] } }.with_indifferent_access,
  "params" => ActionController::Parameters.new("a" => "1", "b" => { "c" => "2" }),
  "open_struct" => OpenStruct.new(a: 1, b: "x"), # rubocop:disable Style/OpenStructUse
  "uri_http" => URI("http://example.com/a?b=1"),
  "uri_https" => URI("https://example.com/"),
  "time_zone" => ActiveSupport::TimeZone["America/Denver"],
  "mime_type" => Mime[:json],
  "sym_keys_mixed" => { 1 => "int", nil => "nil", true => "t", 1.5 => "f", :s => "sym", Date.new(2025, 1, 2) => "d" },
  "bigdecimals" => [BigDecimal("1"), BigDecimal("0.1"), BigDecimal("-0"), BigDecimal("1e20"), BigDecimal("123.456789")],
  "floats" => [1.0, 0.1, 1e20, 1.5e-7, 100.0, 12_345_678.9, -0.0],
  "shared_ref" => (lambda { a = [1, 2]; { "x" => a, "y" => a } }).call,
  "long_string" => ("word " * 40),
  "multiline" => "line1\nline2\n\n  indented\n",
  "unicode" => "Zoë ✓ 日本語  nbsp",
  "control_chars" => "a\tb\u0001c\u007f",
  "set_disallowed" => Set[1, 2],
  "range_disallowed" => (1..5),
  "struct_disallowed" => Struct.new(:x).new(1),
}

handwritten = {
  "anchor_alias" => "---\na: &x\n  b: 1\nc: *x\n",
  "flow_map" => "--- {a: 1, b: [x, y], c: {d: e}}\n",
  "flow_seq_nested" => "--- [1, [2, 3], {a: b}]\n",
  "block_literal" => "--- |\n  line1\n  line2\n",
  "block_folded" => "--- >\n  a\n  b\n\n  c\n",
  "block_keep" => "--- |+\n  a\n\n",
  "comment" => "--- # c\na: 1 # trailing\n# full\nb: 2\n",
  "no_doc_marker" => "a: 1\n",
  "doc_end" => "--- 1\n...\n",
  "multi_doc" => "--- 1\n--- 2\n",
  "explicit_key" => "---\n? a\n: 1\n",
  "tag_int" => "--- !!int '12'\n",
  "tag_float" => "--- !!float '1'\n",
  "tag_seq" => "--- !!seq [1]\n",
  "tag_map" => "--- !!map {a: 1}\n",
  "ruby_obj_unknown" => "--- !ruby/object:Foo\na: 1\n",
  "ruby_hash_plain" => "--- !ruby/hash:Hash\na: 1\n",
  "ruby_sym_tag" => "--- !ruby/sym foo\n",
  "ruby_string_tag" => "--- !ruby/string foo\n",
  "ruby_array_tag" => "--- !ruby/array [1]\n",
  "ruby_exception" => "--- !ruby/exception:StandardError\nmessage: x\n",
  "weak_params" => "--- !ruby/hash:WeakParameters\na: 1\n",
  "date_scalar" => "--- 2025-01-15\n",
  "time_scalar" => "--- 2025-01-15 12:00:00.000000000 Z\n",
  "time_scalar_t" => "--- 2025-01-15T12:00:00Z\n",
  "time_bad_date" => "--- 2025-02-30\n",
  "int_underscore" => "--- 1_000\n",
  "int_comma" => "--- 1,000\n",
  "hex" => "--- 0x1f\n",
  "octal" => "--- 0o17\n",
  "bin" => "--- 0b101\n",
  "sexagesimal" => "--- 1:30\n",
  "sexagesimal_float" => "--- 1:30.5\n",
  "x_underscore" => "--- 0x_\n",
  "bad_indent" => "---\na:\n - 1\n  - 2\n",
  "tab_indent" => "---\na:\n\t- 1\n",
  "dup_key" => "---\na: 1\na: 2\n",
  "empty_doc" => "---\n",
  "only_ws" => "   \n",
  "plain" => "hello",
  "plain_colon" => "a: b: c",
  "unclosed_quote_key" => "---\n\"a: 1\n",
  "bom" => "﻿--- 1\n",
  "crlf" => "---\r\na: 1\r\nb: 2\r\n",
  "merge_key" => "---\nbase: &b\n  x: 1\nd:\n  <<: *b\n  y: 2\n",
  "null_key" => "---\n~: 1\n",
  "empty_value" => "---\na:\nb: 2\n",
  "symbol_plain" => "--- :foo\n",
  "symbol_quoted" => "--- ':foo bar'\n",
  "colon_sym_key" => "---\n:a: 1\n",
}

input = ARGV[0] ? JSON.parse(File.read(ARGV[0])) : []
cases = input.map { |c| [c["source"], c["yaml"]] }
dumped.each { |name, obj| cases << ["dump:#{name}", Psych.dump(obj)] rescue cases << ["dump_failed:#{name}", ""] }
handwritten.each { |name, y| cases << ["hand:#{name}", y] }

out = cases.map do |source, yaml|
  entry = { source:, yaml: }
  begin
    v = YAML.load(yaml)
    entry[:value] = describe_yaml(v)
    begin
      entry[:json] = JSON.parse(ActiveSupport::JSON.encode([v]))[0]
    rescue => e
      entry[:json_error] = e.class.name
    end
    entry[:dump] = Psych.dump(v)
  rescue Exception => e # rubocop:disable Lint/RescueException
    entry[:error] = e.class.name
    entry[:message] = e.message
  end
  entry
end
File.write(ARGV[1] || "psych_diff.json", JSON.pretty_generate(out))
puts out.size
