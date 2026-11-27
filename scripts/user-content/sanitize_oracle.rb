require "json"
ins = ["<p>Hello <b>world</b></p>", "a<br>b", "<div>x</div><div>y</div>", "<script>alert(1)</script>ok", "1 &lt; 2 &amp; 3 > 2", "<p>café&nbsp;bar</p>", "<ul><li>one</li><li>two</li></ul>", "<a href=\"x\">link</a> \"quoted\" 'single'", "<p></p>text", "<style>p{}</style><iframe>x</iframe>z", "<img src=x>pic", "<p>Outcome <em>desc</em><br/>line2</p>\n<p>more</p>"]
puts JSON.generate(ins.map { |i| [i, Sanitize.clean(i)] })
