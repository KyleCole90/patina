def describe_yaml(obj)
  case obj
  when NilClass
    ["nil"]
  when TrueClass
    ["bool", true]
  when FalseClass
    ["bool", false]
  when Integer
    ["int", obj.to_s]
  when Float
    if obj.nan?
      ["float", "nan"]
    elsif obj.infinite?
      ["float", obj > 0 ? "inf" : "-inf"]
    else
      ["float", obj.to_s]
    end
  when BigDecimal
    ["bigdecimal", obj._dump]
  when Symbol
    ["sym", obj.to_s]
  when String
    if obj.encoding == Encoding::ASCII_8BIT && !obj.ascii_only?
      ["binary", obj.unpack1("H*")]
    else
      ["str", obj.encode(Encoding::UTF_8)]
    end
  when DateTime
    t = obj.italy
    ["datetime", t.year, t.month, t.day, t.hour, t.min, t.sec, t.sec_fraction.numerator * 1_000_000_000 / t.sec_fraction.denominator, t.offset.zero?, (t.offset * 86_400).to_i]
  when Date
    ["date", obj.year, obj.month, obj.day]
  when ->(o) { o.class == Time }
    ["time", obj.year, obj.month, obj.day, obj.hour, obj.min, obj.sec, obj.nsec, obj.utc?, obj.utc_offset]
  when Array
    ["array", obj.map { |v| describe_yaml(v) }]
  when ActiveSupport::HashWithIndifferentAccess
    ["hwia", obj.map { |k, v| [describe_yaml(k), describe_yaml(v)] }]
  when Hash
    ["hash", obj.map { |k, v| [describe_yaml(k), describe_yaml(v)] }]
  else
    ivars = if obj.respond_to?(:encode_with)
      coder = Psych::Coder.new(nil)
      obj.encode_with(coder)
      if coder.type == :map
        coder.map.map { |k, v| [describe_yaml(k), describe_yaml(v)] }
      else
        raise "Unsupported coder type #{coder.type} for #{obj.class}"
      end
    else
      obj.instance_variables.map do |iv|
        [describe_yaml(iv.to_s.sub(/^@/, "")), describe_yaml(obj.instance_variable_get(iv))]
      end
    end
    ["object", obj.class.name, ivars]
  end
end
