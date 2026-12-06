require "json"
cases = [
  "http://example.com", "https://example.com/a/b?c=d#e", "HTTP://Example.com", "example.com", "example.com/path?q=1",
  "  http://example.com  ", "", "   ", "ftp://example.com", "mailto:a@b.com", "javascript:alert(1)",
  "http://", "http:///x", "http:/x", "http:example.com", "//example.com/x", "//example.com:8080/x",
  "//example.com:/x", "//user:pw@example.com", "www.example.com:8080/x", "localhost:3000", "/relative/path",
  "relative", "http://exa mple.com", "http://example.com/a b", "http://example.com/?q=a b", "http://example.com/#a b",
  "http://example.com/%zz", "http://example.com/%20", "http://user@example.com:80/x", "http://example.com:abc/",
  "http://[::1]/x", "http://1.2.3.4/x", "http://1.2.3.456/x", "https://ex_ample.com", "http://example.com/<x>",
  "http://example.com/a|b", "http://example.com/a\\b", "http://example.com/{x}", "http://example.com/a^b", "http://ex%41mple.com/",
  "http://example.com?x#y#z", "http://example.com/é", "exa mple.com", "example.com#frag", "?q=1", "#frag",
  "http://example.com:", "https://example.com:443", "Https://x.y", "h://x", "1http://x", "http//x", "http:\\\\x",
  "\thttp://example.com\n", "example.com:", "a:b", "http://example.com/a\"b", "http://example.com/a`b",
  "http://-.~_!$&'()*+,;=:@example.com/", "http://example.com/!$&'()*+,;=:@-._~/", "//", "///x", "//[::1]:80",
  "http://example.com/?a[]=1", "http://example.com/#a[]",
  "&?~%httpftp=", "//@%41:/", "//@h?@%<\na", "//h:0080?/%\n@", "//h?%=\t#", "//u@h:8? &%\n% ",
  "http://h?%\n/", "//h?a b<>", "//:pw@h", "//u:@h", "http//x?%zz", "http://h?%4z", "http://h?%z4",
]
# also fuzzed against Ruby (7,000 random strings, all matching): see
# /scratch/wave18-leftovers/helpers-misc/url/
out = cases.map do |c|
  begin
    v, = CanvasHttp.validate_url(c, allowed_schemes: %w[http https])
    [c, "ok", v]
  rescue CanvasHttp::Error, URI::Error, ArgumentError => e
    [c, "invalid", e.class.name]
  end
end
puts out.to_json
