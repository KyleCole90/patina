# Regenerate rust/crates/core/src/unicode_tables.json in the Rails image.
require "json"
require "unicode_normalize/normalize"
include UnicodeNormalize
puts JSON.generate({
  classes: CLASS_TABLE,
  decompositions: DECOMPOSITION_TABLE,
  compatibility: KOMPATIBLE_TABLE.keys.to_h { |s| [s, s.unicode_normalize(:nfkd)] },
  compositions: COMPOSITION_TABLE
})
