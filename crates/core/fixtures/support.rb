# frozen_string_literal: true

# Shared by generate.rb and check_rust.rb.

FIXNUM_RANGE = (-(2**62)...(2**62))

# A JSON description of a Marshal-able value, in Marshal traversal order.
# Strings, arrays, hashes, times, floats, and bignums seen before become ["ref", n],
# n counting such objects in order of first appearance.
def describe(value, seen = {}.compare_by_identity)
  case value
  when nil then ["nil"]
  when true then ["true"]
  when false then ["false"]
  when Symbol then ["sym", value.to_s]
  when Integer
    return ["int", value.to_s] if FIXNUM_RANGE.cover?(value)

    remember(value, seen) { ["int", value.to_s] }
  when Float
    remember(value, seen) { ["float", [value].pack("G").unpack1("H*")] }
  when String
    remember(value, seen) { ["str", value.encoding.name, value.unpack1("H*")] }
  when Array
    remember(value, seen) { ["array", value.map { |v| describe(v, seen) }] }
  when Hash
    remember(value, seen) do
      entries = value.map { |k, v| [describe(k, seen), describe(v, seen)] }
      ["hash", entries, value.default.nil? ? nil : describe(value.default, seen)]
    end
  when Time
    remember(value, seen) { ["time", value.to_i, value.nsec, value.utc?, value.utc_offset, value.zone] }
  else
    raise "cannot describe #{value.class}"
  end
end

def remember(value, seen)
  return ["ref", seen[value]] if seen.key?(value)

  seen[value] = seen.size
  yield
end

# The real encrypted_cookie_store marshal/unmarshal, as Canvas configures it.
class CookieCodec
  def initialize(secret)
    @store = ActionDispatch::Session::EncryptedCookieStore.new(->(_) {}, secret:, expire_after: 86_400)
  end

  def encode(hash) = @store.send(:marshal, hash, { expire_after: 86_400 })

  # Skips the expiry check so committed fixtures stay readable.
  def decode(value)
    h = @store.send(:unmarshal, value, {})
    h&.delete("timestamp")
    h
  end
end
