# frozen_string_literal: true
# Fixture for user files#show HTML (/users/:id/files/:id) parity (wave 13).
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
owner, owner_p = mk("US Owner")
other, other_p = mk("US Other")
mk_file = ->(name, ct, data) { Attachment.create!(context: owner, filename: name, display_name: name, content_type: ct, uploaded_data: StringIO.new(data)) }
img = mk_file.call("pic.png", "image/png", "\x89PNG\r\n\x1a\nxx")
pdf = mk_file.call("paper.pdf", "application/pdf", "%PDF-1.4")
txt = mk_file.call("notes.txt", "text/plain", "plain")
html = mk_file.call("page.html", "text/html", "<p>hi</p>")
u = owner.id
pages = [
  ["owner image", "/users/#{u}/files/#{img.id}", "owner", 200],
  ["owner pdf", "/users/#{u}/files/#{pdf.id}", "owner", 200],
  ["owner text", "/users/#{u}/files/#{txt.id}", "owner", 302],
  ["other refused", "/users/#{u}/files/#{pdf.id}", "other", 401],
  ["other verifier", "/users/#{u}/files/#{pdf.id}?verifier=#{pdf.uuid}", "other", 200],
  ["anon verifier", "/users/#{u}/files/#{img.id}?verifier=#{img.uuid}", nil, 200],
  ["owner wrap", "/users/#{u}/files/#{pdf.id}?verifier=#{pdf.uuid}&wrap=1", "owner", 200],
  ["owner html redirect", "/users/#{u}/files/#{html.id}", "owner", 302],
  ["owner html cookie set", "/users/#{u}/files/#{html.id}?fd_cookie_set=1", "owner", 200],
  ["owner text cookie set", "/users/#{u}/files/#{txt.id}?fd_cookie_set=1", "owner", 200],
  ["missing", "/users/#{u}/files/999999999", "owner", 404],
]
puts({ owner_p: owner_p.id, other_p: other_p.id, pages: }.to_json)
