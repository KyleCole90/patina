# Decode _normandy_session cookies (one per stdin line) with the test-mode secret.
require "openssl"; require "zlib"; require "base64"; require "cgi"
secret = "8d5b40540d95f26efdeead875ed763b93e5f2dd96ea6926e8a3261730b6588a4d284e59da2d47fd543ab608e7acaee48c5cbfafc73318796bd697d9dbf90d0e6"
key = [secret[0, 32]].pack("H*")
STDIN.readlines.each do |c|
  data = CGI.unescape(c.strip)
  compressed = data.include?(" ")
  iv, enc, _dig, _ts = data.split(/\.| /, 4).map { |x| Base64.urlsafe_decode64(x + "=" * ((4 - x.length % 4) % 4)) rescue Base64.decode64(x) }
  d = OpenSSL::Cipher.new("aes-128-cbc").decrypt; d.key = key; d.iv = iv
  plain = d.update(enc) + d.final
  plain = Zlib::Inflate.inflate(plain) rescue (Zlib::Inflate.new(-Zlib::MAX_WBITS).inflate(plain)) if compressed
  puts Marshal.load(plain).inspect
end
