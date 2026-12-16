# frozen_string_literal: true

require "yaml"
require "json"
require "set"
require "ostruct"

[
  "\x00\xFF".b, { "\xff".b => 1 }, { ("\xFF".b * 128) => ["nested"] },
  { ["abc", { a: 1 }] => ["a", "b"], { "nested" => [1] } => { :s => true } },
  { "multi\nline" => { "x" => 1 } }, { "a" * 129 => nil },
  Set.new([{ a: 1 }, { b: [2] }]), OpenStruct.new(a: "\xff".b),
  [StandardError.new("oops")], { "class" => String },
].each { |value| puts JSON.generate(YAML.dump(value)) }
