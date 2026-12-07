# Print the request soap4r's RPC driver sends (the spec's client), as JSON.
Bundler.require "respondus_soap_endpoint"
require "soap/rpc/driver"
class CapHandler < SOAP::StreamHandler
  def send(_url, conn_data, _soapaction = nil, _charset = nil)
    $captured = conn_data.send_string
    raise "captured"
  end
  def self.create(*) = new
end
def req(method, *args)
  soap = SOAP::RPC::Driver.new("test", "urn:RespondusAPI")
  soap.options["protocol.streamhandler"] = "CapHandler"
  soap.add_method(method, "userName", "password", "context", *args[3..].map(&:first))
  begin
    soap.send(method, *args[0..2], *args[3..].map(&:last))
  rescue => e
    raise unless e.message == "captured"
  end
  $captured
end
puts req("ValidateAuth", "u", "p", "", ["Institution", ""]).inspect
puts req("PublishServerItem", "u", "p", "ctx", ["itemType", "quiz"], ["fileData", "\x0"]).inspect
puts req("GetServerItems", "u", nil, "c&<>\"'é", ["itemType", "course"]).inspect
