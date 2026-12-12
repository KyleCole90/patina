# frozen_string_literal: true

# Prints the claims of each refreshed token in the DUMP bodies given on
# stdin as "name<TAB>body" lines, with the fixed `X-Canvas-Test-Rcs-Host`
# secret. Feed it with: for f in DUMP.*; do printf '%s\t%s\n' "${f##*/}" "$(cat $f)"; done
require "json"
secret = "astringthatisactually32byteslong"
CanvasSecurity.define_singleton_method(:services_signing_secret) { secret }
CanvasSecurity.define_singleton_method(:services_encryption_secret) { secret }
$stdin.read.split("\n").each do |line|
  path, body = line.split("\t", 2)
  token = JSON.parse(body.sub(/\Awhile\(1\);/, ""))["token"] rescue nil
  unless token
    puts "#{File.basename(path)}: #{body[0, 120]}"
    next
  end
  claims = CanvasSecurity::ServicesJwt.new(token, wrapped: false).original_token(ignore_expiration: true)
  puts "#{File.basename(path)}: #{claims.except("jti").to_h.sort.to_h.to_json}"
end
