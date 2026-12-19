# Differential YAML corpus: random Ruby values, their Psych.dump bytes, and a
# tagged JSON form the Rust test (crates/core/tests/yaml_psych_fuzz.rs) turns
# back into a RubyValue. Usage: ruby gen.rb SEED COUNT > corpus.jsonl
require "psych"
require "json"
require "base64"
require "bigdecimal"
require "active_support/all"

class FuzzThing
  def initialize(ivars) = ivars.each { |k, v| instance_variable_set("@#{k}", v) }
end

module Tagger
  ANCHORABLE = [Array, Hash, Time, Date, ActiveSupport::TimeWithZone, ActiveSupport::TimeZone, FuzzThing].freeze
  module_function

  def anchorable?(o) = ANCHORABLE.any? { |k| k === o }

  # Children in Psych's visit order, or nil for scalars.
  def children(o)
    case o
    when ActiveSupport::TimeWithZone then [["utc", o.utc], ["zone", o.time_zone], ["time", o.time]].flatten(1)
    when ActiveSupport::TimeZone then ["name", o.tzinfo.name]
    when FuzzThing then o.instance_variables.flat_map { |iv| [iv.to_s.delete_prefix("@"), o.instance_variable_get(iv)] }
    when Hash then o.flat_map { |k, v| [k, v] }
    when Array then o
    end
  end

  def tag(root)
    seen = {}
    ids = {}
    counter = 0
    walk = lambda do |o|
      if anchorable?(o)
        if seen[o.object_id]
          ids[o.object_id] ||= (counter += 1)
          return
        end
        seen[o.object_id] = true
      end
      children(o)&.each { |c| walk.(c) }
    end
    walk.(root)
    emitted = {}
    conv = lambda do |o|
      if (id = ids[o.object_id]) && anchorable?(o)
        next ["alias", id] if emitted[id]
        emitted[id] = true
        next ["anchor", id, scalar(o, conv)]
      end
      scalar(o, conv)
    end
    conv.(root)
  end

  def time(t)
    [t.year, t.month, t.day, t.hour, t.min, t.sec, t.nsec, t.utc?, t.utc_offset]
  end

  def pairs(h, conv) = h.map { |k, v| [conv.(k), conv.(v)] }

  def scalar(o, conv)
    case o
    when nil then ["nil"]
    when true, false then ["bool", o]
    when Integer then ["int", o.to_s]
    when Float then ["float", [o].pack("G").unpack1("H*")]
    when BigDecimal then ["bigdec", o._dump]
    when String
      if o.encoding == Encoding::ASCII_8BIT && !o.ascii_only?
        ["bin", Base64.strict_encode64(o)]
      else
        ["str", o]
      end
    when Symbol then ["sym", o.to_s]
    when DateTime
      ["datetime", o.year, o.month, o.day, o.hour, o.minute, o.second, (o.sec_fraction * 1_000_000_000).to_i, o.offset.zero?, (o.offset * 86_400).to_i]
    when Date then ["date", o.year, o.month, o.day]
    when ActiveSupport::TimeWithZone
      ["obj", "ActiveSupport::TimeWithZone", [[["str", "utc"], conv.(o.utc)], [["str", "zone"], conv.(o.time_zone)], [["str", "time"], conv.(o.time)]]]
    when ActiveSupport::TimeZone then ["obj", "ActiveSupport::TimeZone", [[["str", "name"], ["str", o.tzinfo.name]]]]
    when Time then ["time", *time(o)]
    when ActiveSupport::HashWithIndifferentAccess then ["hwia", pairs(o, conv)]
    when Hash then ["hash", pairs(o, conv)]
    when Array then ["arr", o.map { |x| conv.(x) }]
    when FuzzThing
      ["obj", "FuzzThing", o.instance_variables.map { |iv| [["str", iv.to_s.delete_prefix("@")], conv.(o.instance_variable_get(iv))] }]
    else raise "untaggable #{o.class}"
    end
  end
end

class Gen
  ATOMS = [
    "0", "00", "01", "07", "08", "09", "1", "12", "123", "9", "0x", "0b", "0o", "x", "b", "e", "E", "e5", "e-3",
    ".", "..", "-", "+", "_", ":", ": ", " :", "::", "#", " #", "# ", "'", "\"", "''", "\\", "/", "\n", "\n\n", "\r", "\t", " ", "  ",
    "y", "Y", "n", "N", "yes", "Yes", "YES", "no", "No", "on", "On", "off", "OFF", "true", "True", "TRUE", "false", "null", "Null", "NULL", "~",
    ".inf", ".Inf", "-.inf", ".nan", ".NaN", "inf", "nan", "<<", "=", "[", "]", "{", "}", ",", ", ", "&", "*", "!", "!!", "|", ">", "%", "@", "`", "?", "? ", "-", "- ", "--", "---", "...",
    "é", "中文", "😀", "\u00a0", "\u0085", "\u2028", "\u2029", "\ufeff", "\u0001", "\u007f", "\u001b", "\u0000", "\u200b", "\u00ff", "Ω", "ß",
    "a", "abc", "Hello", "hello world", "foo_bar", "true_ish", "2024", "-01", "-02", "T", "Z", " Z", "12:30", ":45", "1:20", "+05:00", "1_000", "1,000", "3.14", ".5", "5.", "1e3", "1.0e+3",
    "http://x.com/a?b=c&d=e", "<p>hi</p>", "a b", "trailing ", " leading", "%{x}", "${y}", "\\n", "C:\\path", "a\tb", "line1\nline2",
  ].freeze

  ALNUM = [*"0".."9", *"a".."z", *"A".."Z"].freeze

  def initialize(seed) = @r = Random.new(seed)
  def pick(a) = a[@r.rand(a.size)]
  def chance(p) = @r.rand < p

  def hexstr(n) = Array.new(n) { "0123456789abcdef"[@r.rand(16)] }.join
  def uuid = [hexstr(8), hexstr(4), "4" + hexstr(3), pick(%w[8 9 a b]) + hexstr(3), hexstr(12)].join("-")
  def digits(n) = Array.new(n) { @r.rand(10).to_s }.join

  def shaped
    case @r.rand(24)
    when 0, 1, 2 then uuid
    when 3 then "0" + digits(@r.rand(1..6)) + pick(["", "e3", "-#{hexstr(4)}", hexstr(3)])
    when 4 then digits(@r.rand(1..20))
    when 5 then format("%04d-%02d-%02d", @r.rand(1..9999), @r.rand(0..13), @r.rand(0..32)) + pick(["", " 01:02:03", "T01:02:03Z", " 1:2:3.5 +05:00", "t01:02:03.123-07", "x"])
    when 6 then "#{pick(["", "-", "+"])}#{digits(@r.rand(1..3))}:#{digits(2)}#{pick(["", ":#{digits(2)}", ".#{digits(2)}"])}"
    when 7 then "#{pick(["", "-", "+"])}#{digits(@r.rand(0..4))}#{pick([".", "", "_"])}#{digits(@r.rand(0..4))}#{pick(["", "e#{digits(1)}", "E-#{digits(2)}", "e+#{digits(1)}"])}"
    when 8 then pick(["0x", "0X", "0b", "0o", "0"]) + Array.new(@r.rand(1..6)) { pick(%w[0 1 2 7 8 9 a f g _]) }.join
    when 9 then hexstr(@r.rand(1..40))
    when 10 then Array.new(40) { ALNUM[@r.rand(ALNUM.size)] }.join
    when 11 then Array.new(@r.rand(10..40)) { pick(["word", "a", "longer word", "x" * @r.rand(1..12), " ", "  "]) }.join(" ")
    when 12 then Array.new(@r.rand(1..5)) { Array.new(@r.rand(0..5)) { pick(ATOMS) }.join }.join("\n") + pick(["", "\n", "\n\n", " ", " \n"])
    when 13 then "x" * @r.rand(120..140)
    when 14 then pick(["", " ", "  ", "\n", "\t", "~", "-", "?", ":", "!", "&a", "*a", "#", "@", "`", "%", "|", ">", "'", "\"", ","])
    when 15 then [pick(%w[course user assignment group]), "_", digits(@r.rand(1..14))].join
    when 16 then "#{digits(@r.rand(1..3))}.#{digits(@r.rand(1..3))}.#{digits(@r.rand(1..3))}"
    else Array.new(@r.rand(1..6)) { pick(ATOMS) }.join
    end.dup
  end

  def str
    s = shaped
    s.force_encoding("UTF-8")
    s.valid_encoding? ? s : s.scrub("?")
  end

  def float
    case @r.rand(8)
    when 0 then pick([0.0, -0.0, Float::INFINITY, -Float::INFINITY, Float::NAN, 1e15, 1e16, 1e-4, 1e-5, 0.1, 100.0, 1.0 / 3])
    when 1 then [@r.bytes(8)].pack("a8").unpack1("G").then { |f| f.nan? ? 1.5 : f }
    when 2 then @r.rand(-1000..1000) / 100.0
    else (@r.rand - 0.5) * 10**@r.rand(-8..20)
    end
  end

  def int
    case @r.rand(5)
    when 0 then pick([0, -1, 1, 2**31, 2**63 - 1, -(2**63), 2**63, 2**64 - 1])
    else (@r.rand(2) == 0 ? -1 : 1) * @r.rand(10**@r.rand(1..15))
    end
  end

  def time
    t = Time.at(@r.rand(-2_000_000_000..4_000_000_000), @r.rand(0..999_999_999) * (chance(0.4) ? 0 : 1), :nsec)
    chance(0.5) ? t.utc : t.getlocal(pick(["+05:30", "-07:00", "+00:00", "+14:00", "-12:00", "+09:45"]))
  end

  def scalar
    case @r.rand(30)
    when 0 then nil
    when 1 then chance(0.5)
    when 2, 3 then int
    when 4, 5 then float
    when 6 then BigDecimal(pick(["0", "1.5", "-2.25", "1e20", "0.1", "123456789.987654321", "-0.0", "NaN", "Infinity", "-Infinity"]) + "")
    when 7, 8 then str.to_sym
    when 9 then Date.new(@r.rand(1..9999), @r.rand(1..12), @r.rand(1..28))
    when 10, 11 then time
    when 12 then DateTime.new(@r.rand(1..9999), @r.rand(1..12), @r.rand(1..28), @r.rand(0..23), @r.rand(0..59), @r.rand(0..59), pick(["+00:00", "+05:30", "-07:00"]))
    when 13 then ActiveSupport::TimeWithZone.new(time.utc, ActiveSupport::TimeZone[pick(["UTC", "America/Denver", "Asia/Kolkata", "Etc/UTC"])])
    when 14 then @r.bytes(@r.rand(1..40)).b.then { |b| b.ascii_only? ? b + "\xff".b : b }
    else str
    end
  end

  def key
    case @r.rand(10)
    when 0..3 then str
    when 4..6 then str.to_sym
    when 7 then int
    when 8 then chance(0.3) ? [str, int] : scalar
    else pick([nil, true, 1.5])
    end
  end

  def value(depth = 0)
    return scalar if depth >= 3 || chance(0.55)
    case @r.rand(6)
    when 0, 1 then Array.new(@r.rand(0..4)) { value(depth + 1) }
    when 2, 3 then Array.new(@r.rand(0..4)) { [key, value(depth + 1)] }.to_h
    when 4 then ActiveSupport::HashWithIndifferentAccess.new(Array.new(@r.rand(0..4)) { [str, value(depth + 1)] }.to_h)
    else FuzzThing.new(Array.new(@r.rand(0..3)) { |i| ["iv#{i}", value(depth + 1)] }.to_h)
    end
  end

  def shared
    t = time
    s = time
    { "created_at" => t, "updated_at" => t, "id" => int, "list" => (a = [str]), "again" => a, "d" => (d = Date.new(2020, 1, 2)), "d2" => d, "w" => s, "w2" => s }
  end
end

seed = Integer(ARGV[0] || 1)
count = Integer(ARGV[1] || 1000)
g = Gen.new(seed)
named = File.exist?(ARGV[2].to_s) ? JSON.parse(File.read(ARGV[2])) : []
cases = named.map { |s| s.dup.force_encoding("UTF-8") }
cases += named.map { |s| { s => [s] } }
cases << g.shared
cases += Array.new(count) { |i| i.even? ? g.value : g.scalar }
cases.each_with_index do |v, i|
  width = (i % 10 == 9) ? -1 : nil
  dump = width ? Psych.dump(v, line_width: -1) : Psych.dump(v)
  puts JSON.generate({ "i" => i, "w" => width, "v" => Tagger.tag(v), "y" => dump })
rescue => e
  warn "skip #{i}: #{e.class} #{e.message}"
end
