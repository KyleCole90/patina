# frozen_string_literal: true

# Builds the CanvasSanitize parity corpus: every HTML-ish string literal in the
# sanitizer and user-content specs, the XSS fixtures, and hand-written CSS,
# protocol and parser edge cases, each paired with what
# Sanitize.clean(input, CanvasSanitize::SANITIZE) and Sanitize.clean(input)
# return.
#
#   docker compose run --rm --no-deps -T web bundle exec ruby \
#     rust/scripts/html-content/sanitize_corpus.rb > rust/crates/a11y/tests/fixtures/sanitize_corpus.json

require "json"
require "ripper"
require_relative "../../../gems/canvas_sanitize/lib/canvas_sanitize/canvas_sanitize"

root = File.expand_path("../../..", __dir__)
spec_files = Dir[
  "#{root}/gems/canvas_sanitize/spec/**/*_spec.rb",
  "#{root}/spec/lib/user_content_spec.rb",
  "#{root}/spec/lib/api/html/*_spec.rb",
  "#{root}/spec/lib/api_spec.rb",
  "#{root}/spec/lib/cc/cc_helper_spec.rb"
]

inputs = []
spec_files.sort.each do |f|
  Ripper.lex(File.read(f)).each do |(_, type, tok)|
    next unless type == :on_tstring_content
    next unless tok.include?("<") || tok.include?("style") || tok.include?(":")

    inputs << tok
  end
end
Dir["#{root}/gems/canvas_sanitize/spec/fixtures/xss/*"].sort.each { |f| inputs << File.read(f) }

styles = [
  "color: red", "color:red;", "  color: red ;  ", "color: red; background: blue", "COLOR: Red",
  "color: red !important", "color: red ! important", "color: red !IMPORTANT;", "foo: bar; color: red",
  "color: red;;", ";color: red", "; ; color: red", "color", "color:", ": red", "color: ;", "  ",
  "123: red; color: blue", "*zoom: 1; color: red", "_height: 1px", "-moz-border-radius: 2px; color: red",
  "background: url(foo.png)", "background: url('foo.png')", "background: url(\"http://x/y.png\")",
  "background: url(javascript:alert(1))", "background: url('javascript:alert(1)')", "background: URL(  foo.png  )",
  "background: url( 'a.png' 'b.png' )", "background: url(foo bar)", "background: url(a\"b)", "background-image: url(data:image/png;base64,AAA)",
  "width: expression(alert(1))", "width: EXPRESSION(alert(1))", "width: expres\\sion(alert(1))", "width: calc(100% - 10px)",
  "color: rgb(1, 2, 3)", "color: rgba(1,2,3,.5)", "background-image: image('a.png')", "background-image: image-set('a.png' 1x)",
  "background-image: image('javascript:x')", "background-image: linear-gradient(red, blue)", "font-family: 'Comic Sans MS', serif",
  "font-family: \"Lato\"", "font-family: 'unclosed", "font-family: \"bad\nstring\"", "color: red /* comment */", "/* c */ color: red",
  "color: /* x */ red", "color: red; /* unclosed", "<!-- color: red -->", "color: red -->", "color: \\72 ed", "color: r\\ed",
  "c\\olor: red", "color: #fff", "color: #FFF; margin: 0 auto", "margin: -1px +2px .5em 1e3px", "width: 50%", "line-height: 1.5",
  "content: \"\\\"\"", "color: red\nbackground: blue", "color: red\r\nmargin: 0", "color:\tred", "color: red\fmargin: 0",
  "@import url(x.css); color: red", "@media print { color: red }; color: blue", "color: red; @foo bar;", "{color: red}", "color: {red}",
  "color: [red", "color: (red", "color: red)", "color: red]", "color: red}", "width: 10px !important; height: 5px",
  "background: red url(x.png) no-repeat", "text-decoration: underline", "unicode-range: U+0025-00FF", "font: 12px/1.5 u+abc",
  "list-style-image: url(a.png)", "cursor: url(x.cur), auto", "zoom: 1", "color: red;color: blue", "COLOR:RED;Width:1PX",
  "border: 1px solid #000; border-radius: 3px; padding: 2px 4px", "display: none", "position: fixed; top: 0",
  "color: re\u0000d", "color: é", "font-family: ＭＳ ゴシック", "background: url(http://a/b c.png)", "background: url(  )",
  "background:url(x.png)", "width: 1px; expression(alert(1))", "x: expression(1); color: red", "color: red; x: url(javascript:1); y: 2",
  "background: url(\\6a avascript:alert(1))", "background: url(&#106;avascript:x)", "a:b:c", "color::red", "color: red; ; ;",
  "margin: 0px!important", "color: \"red", "color: 'red'", "color: red\\", "color: red\\\n", "font: 12px 'a\\\nb'",
  "padding:1px;margin:2px;", " padding : 1px ", "color: red ;margin:0", "color :red", "--custom: 1; color: red", "color: var(--x)",
  "transform: rotate(45deg)", "filter: blur(2px)", "behavior: url(x.htc)", "-ms-filter: x", "width: 10px !important !important",
  "color: red !imp", "font-weight: bold; font-style: italic", "color: !important", "color: red; !important", "background: url(x.png) , url(y.png)", "background: u+1"
]
inputs.concat(styles.map { |s| %(<span style="#{s.gsub("&", "&amp;").gsub('"', "&quot;")}">x</span>) })
inputs.concat(styles.map { |s| %(<p style='#{s.gsub("&", "&amp;").gsub("'", "&#39;")}'>y</p>) })

inputs.concat [
  "", " ", "plain text", "a & b < c > d", "&amp; &lt; &gt; &quot; &nbsp; &#39; &copy;", "x y", "tab\there",
  "<pre>\nfoo</pre>", "<pre>\n\nfoo</pre>", "<pre>foo\n</pre>", "<textarea>\n\nx</textarea>", "<listing>\n\nx</listing>",
  "<p>unclosed", "<b><i>misnested</b></i>", "<table><tr><td>a</td></tr></table>", "<table>text<tr><td>a</table>",
  "<ul><li>a<li>b</ul>", "<a href='javascript:alert(1)'>x</a>", "<a href=' javascript:alert(1)'>x</a>",
  "<a href=\" javascript:alert(1)\">x</a>", "<a href=\" http://x\">x</a>", "<a href='  http://x  '>x</a>",
  "<a href='HTTP://X'>x</a>", "<a href='mailto:a@b'>m</a>", "<a href='tel:1'>t</a>", "<a href='ftp://x'>f</a>",
  "<a href='data:text/html,x'>d</a>", "<a href='/relative path'>r</a>", "<a href='a\"b'>q</a>", "<a href='#frag'>h</a>",
  "<a href='java&#58;script:x'>e</a>", "<a href='java&#x3a;x'>e</a>", "<a href='java&#0000058;x'>e</a>",
  "<a href='//evil.com'>e</a>", "<a href='x:y'>e</a>", "<a href='/a:b'>e</a>", "<a href='?a:b'>e</a>",
  "<a name='a b\"c' href='x'>n</a>", "<div name='a b'>n</div>", "<img src='x.png' alt='a'>", "<img src='javascript:x'>",
  "<img src='data:image/png;base64,AA'>", "<video src='data:video/mp4,AA'></video>", "<audio src='blob:x'></audio>",
  "<iframe src='http://x'>inner <b>text</b></iframe>", "<iframe src='javascript:x'></iframe>", "<object data='x.swf'><param name='a' value='b'></object>",
  "<embed src='x.swf'>", "<blockquote cite='javascript:x'>q</blockquote>", "<q cite='http://x'>q</q>",
  "<div id='a b\tc'>i</div>", "<div id='a b'>i</div>", "<div id=' '>i</div>", "<span id='x y' style='color:red'>s</span>",
  "<div data-foo='1' data-xml='2' data-method='post' data-kyle-menu='x' data-Foo-Bar='y' data-é='z' data-1x='w' data-_a='v'>d</div>",
  "<div onclick='x' class='c' title='t' dir='rtl' lang='en' role='button' aria-label='l' tabindex='1'>a</div>",
  "<script>alert(1)</script>after", "<style>p{color:red}</style>after", "<noscript>no</noscript>after", "<xmp><b>x</b></xmp>after",
  "<svg><circle/><text>t</text></svg>after", "<svg><foreignObject><p>x</p></foreignObject></svg>after",
  "<math><mi>x</mi><mo>+</mo><mn>1</mn></math>", "<math><semantics><mi>x</mi><annotation encoding='TeX'>x</annotation></semantics></math>",
  "<math><semantics definitionURL='http://x'><mi>x</mi></semantics></math>", "<math><mi mathvariant='bold' style='color:red'>x</mi></math>",
  "<math><maction xlink:href='http://x' actiontype='toggle'><mi>x</mi></maction></math>", "<math><mtext><b>bold</b></mtext></math>",
  "<math><annotation-xml encoding='text/html'><b>x</b></annotation-xml></math>", "<math><mglyph src='x.png'/></math>",
  "<math><svg><x/></svg></math>", "<math><mi>a</mi><p>break</p></math>",
  "<!-- comment -->x", "<!DOCTYPE html>x", "<![CDATA[x]]>y", "<?php echo 1 ?>z", "<template><b>t</b></template>after",
  "<div><template>t</template></div>", "<html><head><title>t</title></head><body><p>b</p></body></html>",
  "<body onload='x'><p>b</p></body>", "<head><meta charset='x'></head>y", "<form action='x'><input name='a'></form>",
  "<button>b</button>", "<select><option>o</option></select>", "<label>l</label>", "<div><p>a</div>b", "<h1>a<h2>b",
  "<span>a</span><div>b</div><p>c</p><br>d<hr>e", "<address>a</address><article>b</article><nav>c</nav>",
  "<custom-el foo='1'>c</custom-el>", "<foo:bar>ns</foo:bar>", "<b foo:bar='1' xmlns:foo='x'>a</b>", "<b xmlns='x'>a</b>",
  "<font color='red' face='x' size='2'>f</font>", "<table border='1' cellpadding='2' summary='s'><caption>c</caption><colgroup><col span='2'></colgroup></table>",
  "<td colspan='2'>x</td>", "<ruby>漢<rp>(</rp><rt>kan</rt><rp>)</rp></ruby>", "<details open><summary>s</summary>d</details>",
  "<time datetime='2020'>t</time>", "<picture><source srcset='x'><img src='y'></picture>", "<map name='m'><area href='javascript:x' shape='rect'><area href='/x'></map>",
  "<track src='x.vtt' kind='captions'>", "<source src='x.mp4' type='video/mp4'>", "<video controls poster='javascript:x'><source src='x'></video>",
  "<a href='x' target='_blank' rel='noopener'>t</a>", "<img src='x' width='1' height='2' usemap='#m' longdesc='javascript:x'>",
  "<div style='color:red' STYLE='margin:0'>dup</div>", "<div class='a' class='b'>dup</div>", "<P CLASS='X'>Up</P>",
  "<a href=x>unquoted</a>", "<a href='x'\n>nl</a>", "<p>line1\r\nline2\rline3</p>", "a\u0001b\u0008c\u000bd\u007fe\u0085f﷐g￿h",
  "\u0000nul", "<p>\u0000</p>", "<div>" * 50 + "deep" + "</div>" * 50, "<p>&unknown; &amp &lt &#xZZ; &#0;</p>",
  "<p title='&lt;b&gt;'>t</p>", "<p title=\"a'b\">t</p>", "<p title='a b'>t</p>", "<p title='a>b'>t</p>",
  "<img src=\"x\" onerror=\"alert(1)\">", "<IMG SRC=JaVaScRiPt:alert('XSS')>", "<a href=\"jav&#x09;ascript:alert(1)\">x</a>",
  "<a href=\"jav\tascript:alert(1)\">x</a>", "<a href=\"&#14;javascript:alert(1)\">x</a>", "<base href='x'>", "<link rel='x' href='y'>",
  "<p>a<br/>b<br />c</p>", "<p/>", "<br></br>", "</p>", "<div><div></div>", "<sup>1</sup><sub>2</sub><small>s</small><strike>k</strike><u>u</u><tt>t</tt>",
  "<legend>l</legend><samp>s</samp><var>v</var><kbd>k</kbd><dfn>d</dfn><bdo dir='rtl'>b</bdo><acronym title='a'>a</acronym><mark>m</mark>",
  "<figure><figcaption>c</figcaption></figure>", "<dl><dt>t</dt><dd>d</dd></dl>", "<ol start='3' type='a'><li value='2'>x</li></ol>",
  "<p style=\"background: url(&quot;javascript:alert(1)&quot;)\">x</p>", "<p style=\"\">empty</p>", "<p style=\"   \">ws</p>",
  "<p style=\"foo: bar\">dropped</p>", "<span class=\"math_equation\"><img class=\"equation_image\" src=\"/equation_images/x\"></span>",
  "<iframe src=\"/media_objects_iframe/m-1\" allow=\"fullscreen\" allowfullscreen data-media-id=\"m-1\"></iframe>",
  "<math xmlns:xlink='http://www.w3.org/1999/xlink'><mi xlink:href='/x'>x</mi></math>", "<math><mi xml:lang='en'>x</mi></math>",
  "<math xmlns='http://www.w3.org/1998/Math/MathML' xmlns:foo='x'><mi>x</mi></math>", "<math><mi xlink:href='javascript:x'>x</mi></math>",
  "<math><mi xlink:title='t' xlink:foo='f'>x</mi></math>", "<pre><script>x</script>\nfoo</pre>", "<pre><b>\nx</b></pre>",
  "<pre>\r\nfoo</pre>", "<div><pre>\n</pre></div>", "<template><style>p{}</style><p>a</p></template>",
  "<p>\u{1F600} emoji \u{10FFFF}</p>", "<p>\u{1FFFE}x</p>", "<div>\n  <p>indent</p>\n</div>\n"
]

# Seeded random fragments: CSS token soup in style attributes, and tag soup.
rng = Random.new(18)
css_bits = ["color", "COLOR", "background", "width", "foo", "-x", "--v", "*zoom", "_h", ":", "::", ";", ";;", " ", "  ", "\t", "\n",
            "red", "url(", "url( ", "URL(", ")", "(", "'", "\"", "a.png", "javascript:x", "http://h/", "data:x", "\\", "\\61 ",
            "/*", "*/", "<!--", "-->", "{", "}", "[", "]", "!", "important", "!important", "expression(", "expres", "sion(",
            "image(", "image-set(", "calc(", "1px", "-1.5em", "+.5", "1e3", "50%", "#fff", "#", "@media", "@import", "u+1F", "U+0-7F",
            "\u00e9", "\u3042", ",", "/", "=", "~=", "|", "$", "^=", "\r\n", "\f", "&", "<", ">", "\u00a0"]
1500.times do
  css = Array.new(rng.rand(1..9)) { css_bits[rng.rand(css_bits.size)] }.join
  inputs << %(<span style="#{css.gsub("&", "&amp;").gsub('"', "&quot;")}">r</span>)
end
html_bits = ["<p>", "</p>", "<div>", "</div>", "<b>", "</b>", "<span style='color:red'>", "</span>", "<a href='/x'>", "<a href='javascript:y'>",
             "</a>", "<script>", "</script>", "<style>", "</style>", "<iframe src='/i'>", "</iframe>", "<pre>", "</pre>", "\n", " ", "text",
             "&amp;", "&nbsp;", "&lt;", "<br>", "<hr>", "<img src='x'>", "<table>", "<tr>", "<td>", "</table>", "<ul>", "<li>", "</ul>",
             "<math>", "<mi>", "</math>", "<svg>", "</svg>", "<template>", "</template>", "<!--", "-->", "<foo>", "</foo>", "<h1>",
             "<select>", "<option>", "<textarea>", "<noscript>", "</noscript>", "<object>", "<param name='a'>", "<font color=x>", "\u00e9"]
800.times do
  inputs << Array.new(rng.rand(1..12)) { html_bits[rng.rand(html_bits.size)] }.join
end

inputs = inputs.uniq
out = inputs.map do |i|
  canvas = begin
    Sanitize.clean(i, CanvasSanitize::SANITIZE)
  rescue => e
    { "error" => e.class.name }
  end
  default = begin
    Sanitize.clean(i)
  rescue => e
    { "error" => e.class.name }
  end
  { "in" => i, "canvas" => canvas, "default" => default }
end
puts JSON.pretty_generate(out)
