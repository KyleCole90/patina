from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json

BASE = "http://w26-metadata:8080"
XML = """<EntityDescriptor xmlns="urn:oasis:names:tc:SAML:2.0:metadata" entityID="https://idp.example.edu">
  <IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol" WantAuthnRequestsSigned="true">
    <SingleLogoutService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.edu/logout"/>
    <NameIDFormat>urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress</NameIDFormat>
    <SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.edu/login"/>
  </IDPSSODescriptor>
</EntityDescriptor>"""


class Metadata(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get("If-None-Match") == '"same"':
            self.send_response(304)
            self.end_headers()
            return
        if self.path == "/saml":
            body = XML
        elif self.path == "/bad":
            body = "<notMetadata/>"
        elif self.path == "/jwks":
            body = '{"keys":[]}'
        elif self.path == "/discovery":
            body = json.dumps(dict(issuer=BASE, authorization_endpoint=BASE + "/authorize", token_endpoint=BASE + "/token",
                                   userinfo_endpoint=BASE + "/info", jwks_uri=BASE + "/jwks"))
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/xml" if body.startswith("<") else "application/json")
        self.send_header("ETag", '"same"')
        self.end_headers()
        self.wfile.write(body.encode())


if __name__ == "__main__":
    ThreadingHTTPServer(("", 8080), Metadata).serve_forever()
