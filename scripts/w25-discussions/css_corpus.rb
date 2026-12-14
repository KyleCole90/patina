require "css_parser"
require "json"
require "active_support/core_ext/object/blank"
load "/usr/src/app/app/models/accessibility/css_attributes_helper.rb"
include Accessibility::CssAttributesHelper
srand(25)
FRAG = ["color", "background", "background-color", "background-image", "font-size", "font-weight", "COLOR", " Font-Size ",
        ":", ";", " ", "  ", "\t", "\n", "\r\n", "{", "}", "\"", "'", "\\", "\\\\", "(", ")", "/*", "*/", "<!--", "-->",
        "!important", " !IMPORTANT", "!importantx", "#fff", "#FFF000", "#abc", "#12", "#abcé", "#ffffff;", "red", "url(a;b)",
        "linear-gradient(#000, #fff)", "12px", "1_000px", "1__0px", "_5px", "1.5em", "14pt", "2rem", "bold", "700",
        "@media screen", "@media", "@charset", "@import url(x.css);", "@import 'y';", ",", "placeholder", "é", "ß",
        "display: none", "x", "1e3px", "-3px", "+4px", ".5px", "0x10px", "1_0.5_5px", "1._5px"]
cases = []
File.read(ARGV[0]).split("\n---\n").each { |c| cases << c } if ARGV[0]
PROPS = ["color", "background", "background-color", "background-image", "font-size", "font-weight", "COLOR", " Font-Size ", "BACKGROUND"]
VALS = ["#fff", "#FFF000", "#abc", "#12", "#abcé", "#ßé", "red", "url(a;b) #123", "url(x) #abcdef", "linear-gradient(#000, #fff) #0f0",
        "repeating-linear-gradient(#111,#222) #333", "12px", "1_000px", "1__0px", "_5px", "1.5em", "14pt", "2rem", "bold", "700",
        "#fff !important", "#000!IMPORTANT", "!important", " !important !important", "!importantx", "#fff!important;", "",
        "1e3px", "-3px", "+4px", ".5px", "1_0.5_5px", "1._5px", "#ab_c", "#abc d", "inherit", "20px bold"]
NOISE = ["{", "}", "\"", "'", "\\", "(", ")", "/*", "*/", "/* c */", "<!--", "-->", "\n", "\n  \n", "\r\n", "\t", "@media screen {",
         "@charset 'x';", "@import url(x.css);", ",", "placeholder {", "} placeholder {", ";", ";;", ":", "é"]
4000.times do
  decls = Array.new(rand(1..4)) { "#{PROPS.sample}:#{[" ", "", "  "].sample}#{VALS.sample}" }
  s = decls.join([";", "; ", " ;"].sample)
  rand(0..3).times { i = rand(0..s.length); s = s[0, i] + NOISE.sample + s[i..] }
  s += ";" if rand < 0.3
  cases << s
end
def run
  JSON.parse(JSON.generate(yield))
rescue => e
  { "raise" => e.class.name }
end
cases.each do |s|
  out = { "style" => s,
          "font_size" => run { extract_font_size(s) },
          "font_weight" => run { extract_font_weight(s) },
          "color" => run { extract_color(s, "color") },
          "background" => run { extract_color(s, "background") },
          "bg_color" => run { extract_background_color(s) } }
  puts JSON.generate(out)
end
