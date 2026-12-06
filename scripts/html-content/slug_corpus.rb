# frozen_string_literal: true

# Stringex/titleize parity corpus: String#to_url, WikiPage.url_for and
# String#titleize (with Canvas's inflections) over spec string literals,
# hand-written punctuation/entity/Unicode cases and seeded random strings.
#
#   docker compose run --rm --no-deps -T -e RAILS_ENV=test web bundle exec rails runner \
#     rust/scripts/html-content/slug_corpus.rb > rust/crates/web/tests/fixtures/slug_corpus.json

require "json"
require "ripper"

root = File.expand_path("../../..", __dir__)
inputs = []
Dir["#{root}/spec/models/wiki_page_spec.rb", "#{root}/spec/apis/v1/pages_api_spec.rb", "#{root}/spec/models/eportfolio*_spec.rb",
    "#{root}/spec/controllers/wiki_pages*_spec.rb", "#{root}/spec/selenium/wiki_pages*/**/*.rb", "#{root}/gems/canvas_stringex/spec/**/*.rb"].sort.each do |f|
  Ripper.lex(File.read(f)).each do |(_, type, tok)|
    inputs << tok if type == :on_tstring_content && tok.size < 120
  end
end

inputs.concat [
  "", " ", "front page", "Front Page", "My Page!", "A & B", "a&b", "a & b", "100%", "50 % off", "C#", "#1", "user@example.com",
  "$5", "$5.50", "costs $5.50 now", "£3.20", "£", "¥100", "a*b", "a/b", "a\\b", "a.b", "a. b", "...", "wait...", "a....b",
  "it's", "'quoted'", "\"double\"", "don't stop", "rock 'n' roll", "a_b", "a-b", "a--b", "-lead", "trail-", "  spaced  out  ",
  "tab\there", "new\nline", "&amp;", "&lt;b&gt;", "&eacute;t&eacute;", "&Aring;", "&nbsp;x", "&#8220;q&#8221;", "&#8217;", "&#8230;",
  "&#8211; &#8212;", "&#215;", "&trade; &#174; &copy;", "&cent; &pound;", "&frac14; &frac12; &frac34;", "&deg;", "&unknown; x",
  "<b>bold</b> title", "<a href='x'>link</a>", "<!-- c -->x", "<br/>a", "<p class=\"x\">p</p>", "<img src=x>", "a < b > c",
  "café", "Café Crème", "naïve", "Ærøskøbing", "straße", "Ελληνικά", "Русский текст", "日本語", "中文标题", "한국어", "עברית",
  "العربية", "हिन्दी", "ไทย", "Tiếng Việt", "カタカナ", "カタカナ & ひらがな", "テスト ページ", "ページ?", "ﾊﾝｶｸ", "ー・", "😀 emoji",
  "a b", "‘smart’", "“dq”", "em—dash", "en–dash", "ellipsis…", "½ cup", "x²", "№5",
  "ﬁ ligature", "ǅ", "İstanbul", "ΣΑΣ", "Ⅳ", "١٢٣", "́accent", "é", "hello_world", "HelloWorld", "helloWorld",
  "HTMLParser", "GraphQL API", "OAuth2 setup", "CSV export", "my_id", "user_id", "page-id", "ID", "x_id_y", "IMSGlobal",
  "LLMs", "pkce", "a::b", "Foo::BarBaz", "week-1-intro", "Week 1: Intro", "Q&A", "FAQ's", "(parens)", "[brackets]", "{braces}",
  "a?b", "a!b", "semi;colon", "co:lon", "com,ma", "caret^", "under_score", "a__b", "1st", "2nd-page", "o'neil", "rock`n", "x(y)z",
  "mcdonald's", "l'école", "it’s", "ab’cd", "a'b'c", "page 2", "Page-2", "page_2", "PAGE TWO", "ünïcödé-slug", "slug-ünï"
]

rng = Random.new(18)
bits = ["a", "B", "z", " ", "-", "_", ".", "&", "#", "@", "$", "%", "*", "/", "\\", "'", "\"", "1", "2", "é", "ñ", "ß", "日", "カ", "ア",
        "&amp;", "&nbsp;", "<b>", "</b>", "...", "£", "¥", "?", "!", ":", "(", ")", "Ω", "😀", " ", "\t", "ID", "Csv", "OAuth"]
600.times { inputs << Array.new(rng.rand(1..8)) { bits[rng.rand(bits.size)] }.join }

inputs = inputs.uniq
out = inputs.map do |i|
  { "in" => i, "to_url" => i.to_url, "url_for" => WikiPage.url_for(i), "titleize" => i.titleize }
end
puts JSON.pretty_generate(out)
