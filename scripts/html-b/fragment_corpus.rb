# frozen_string_literal: true

# Builds the api_user_content fragment parity corpus: what
# Nokogiri::HTML5.fragment(input, nil, max_tree_depth: 10_000).to_html
# returns, the parse and serialize `UserContent::HtmlRewriter` and
# `Api::Html::Content` do. Inputs: every sanitize corpus input, its
# sanitized output (stored content), and foreign, raw-text and template
# cases. Run in a Rails container with the sanitize corpus at /tmp:
#
#   docker cp rust/crates/a11y/tests/fixtures/sanitize_corpus.json canvas-test-server-9:/tmp/
#   docker exec -i canvas-test-server-9 bundle exec rails runner - \
#     < rust/scripts/html-b/fragment_corpus.rb > rust/crates/a11y/tests/fixtures/fragment_corpus.json

require "json"

sanitize = JSON.parse(File.read("/tmp/sanitize_corpus.json"))
inputs = []
sanitize.each do |c|
  inputs << c["in"]
  inputs << c["canvas"] if c["canvas"].is_a?(String)
end

raw = %w[script style xmp iframe noembed noframes plaintext noscript textarea title pre listing]
raw.each do |t|
  inputs << "<#{t}>a<b>&amp;&lt;c</b> d</#{t}>e"
  inputs << "<#{t}>\nfirst</#{t}>"
  inputs << "<div><#{t}>x</#{t}></div>"
  inputs << "<svg><#{t}>a<b>c</b></#{t}></svg>"
  inputs << "<math><#{t}>a<b>c</b></#{t}></math>"
end
void = %w[area base basefont bgsound br col embed frame hr img input keygen link meta param source track wbr image]
void.each do |t|
  inputs << "<p><#{t} a=\"1\">x</p>"
  inputs << "<svg><#{t} a=\"1\"></#{t}></svg>"
  inputs << "<math><#{t}/></math>"
end
inputs += [
  "<math><mi>x</mi><mo>=</mo><mfrac><mn>1</mn><mn>2</mn></mfrac></math>",
  "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"block\"><semantics><mrow><mi>a</mi></mrow><annotation encoding=\"application/x-tex\">a&lt;b</annotation></semantics></math>",
  "<math><annotation-xml encoding=\"text/html\"><p>h</p></annotation-xml></math>",
  "<math><mtext><b>bold</b></mtext></math>",
  "<math definitionURL=\"x\"><mi mathvariant=\"bold\">X</mi></math>",
  "<p><math><mi>x</mi></p>",
  "<math><mi>x</math><p>y</p>",
  "<svg viewbox=\"0 0 10 10\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"><a xlink:href=\"/files/1\"><text>t</text></a></svg>",
  "<svg><foreignobject><p>q</p></foreignobject><lineargradient></lineargradient></svg>",
  "<svg><image href=\"/courses/1/files/2/preview\"/><use xlink:href=\"#a\"/></svg>",
  "<svg><desc><b>x</b></desc><title>t</title></svg>",
  "<svg xml:lang=\"en\" xml:space=\"preserve\"><g/></svg>",
  "<svg><p>breakout</p></svg>",
  "<template><b>t</b><td>c</td></template>",
  "<template><template>n</template></template>",
  "<div><template><p>a</p>b</template></div>",
  "<table><template><tr><td>1</td></tr></template></table>",
  "<!-- c --><p>a<!--x-->b</p><!---->",
  "<!--a--b-->",
  "<p>a&nbsp;b &amp; c &lt; d &gt; e \"q\" 'a'</p>",
  "<p title=\"a&nbsp;&amp;&quot;&lt;&gt;'\">x</p>",
  "<a href=\"/files/1?x=1&amp;y=2\">l</a>",
  "<p>\u0000nul<img src=\"a\u0000b\"></p>",
  "<?php x ?><p>a</p>",
  "<!DOCTYPE html><p>a</p>",
  "<html><head><title>t</title></head><body class=\"b\"><p>a</p></body></html>",
  "<body><p>b</p></body>",
  "<frameset><frame></frameset>",
  "<p>unclosed<div>block</div>",
  "<b><i>mis</b>nested</i>",
  "<table><tr><td>a</td></tr>text</table>",
  "<ul><li>a<li>b</ul>",
  "<image src=\"x\">",
  "<isindex>",
  "<A HREF=\"X\" ID=Y>z</A>",
  "<p a=1 a=2>dup</p>",
  "<p x:y=\"1\" xmlns:foo=\"u\" xml:lang=\"en\">ns attrs</p>",
  "<custom-el data-x=\"1\">c</custom-el>",
  "<noscript><p>n</p></noscript>",
  "<p>\r\nCRLF\rCR</p>",
  "   leading and trailing   ",
  "plain text only",
  "<span>\u{1F600} emoji é</span>",
  "<pre>\n\nx</pre>",
  "<textarea>\n\nx</textarea>",
  "<iframe src=\"/courses/1/files/2/preview\"><p>fallback</p></iframe>",
  "<object data=\"/courses/1/files/3/download\"><param name=\"movie\" value=\"x\"><embed src=\"y\"></object>",
  "<select><option>a</option><div>b</div></select>",
]

out = inputs.uniq.map do |input|
  html = Nokogiri::HTML5.fragment(input, nil, max_tree_depth: 10_000).to_html
  { "in" => input, "out" => html }
rescue => e
  { "in" => input, "out" => { "error" => e.class.name } }
end
puts JSON.pretty_generate(out)
