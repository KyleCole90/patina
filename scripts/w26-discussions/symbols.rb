# frozen_string_literal: true

# Capture the standalone symbols recognized by Canvas's Ritex parser.
# Run in the web container and redirect to a11y/src/ritex_symbols.json.
require "json"
require "ritex"

symbols = {}
Ritex::MathML::ENTITIES.keys.sort.each do |name|
  begin
    result = Ritex::Parser.new.parse("\\#{name}", nowrap: true)
    symbols[name] = result unless result.empty?
  rescue Ritex::Error, Ritex::LexError, Racc::ParseError
    next
  end
end
puts JSON.generate(symbols)
