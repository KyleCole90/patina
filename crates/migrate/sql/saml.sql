-- AuthenticationProvider::SAML#persist_metadata. XML attributes are encoded by PostgreSQL.
WITH providers AS (
    SELECT id,replace(replace(replace(replace(coalesce(idp_entity_id,''),'&','&amp;'),'<','&lt;'),'>','&gt;'),'"','&quot;') AS entity,
        replace(replace(replace(replace(coalesce(log_in_url,''),'&','&amp;'),'<','&lt;'),'>','&gt;'),'"','&quot;') AS login,
        replace(replace(replace(replace(log_out_url,'&','&amp;'),'<','&lt;'),'>','&gt;'),'"','&quot;') AS logout,
        (SELECT string_agg(format($key$    <md:KeyDescriptor use="signing">
      <dsig:KeyInfo>
        <dsig:X509Data>
          <dsig:X509Certificate>%s</dsig:X509Certificate>
        </dsig:X509Data>
      </dsig:KeyInfo>
    </md:KeyDescriptor>
$key$,regexp_replace(cert,'-----[^-]+-----|[[:space:]]','','g')),'')
         FROM jsonb_array_elements_text(CASE jsonb_typeof(settings->'signing_certificates')
             WHEN 'array' THEN settings->'signing_certificates'
             WHEN 'string' THEN jsonb_build_array(settings->'signing_certificates') ELSE '[]' END) cert) AS keys
    FROM authentication_providers WHERE id BETWEEN $1 AND $2 AND auth_type='saml' AND NOT settings ? 'metadata'
), generated AS (
    SELECT id,format($xml$<?xml version="1.0"?>
<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:dsig="http://www.w3.org/2000/09/xmldsig#" xmlns:xenc="http://www.w3.org/2001/04/xmlenc#" entityID="%s" ID="_%s">
  <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
%s%s    <md:SingleSignOnService Location="%s" Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect"/>
  </md:IDPSSODescriptor>
</md:EntityDescriptor>
$xml$,entity,gen_random_uuid(),keys,
        CASE WHEN logout<>'' THEN format($slo$    <md:SingleLogoutService Location="%s" Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect"/>
$slo$,logout) END,login) AS metadata FROM providers
)
UPDATE authentication_providers p SET settings='{"federated_attributes":{}}'::jsonb||p.settings||jsonb_build_object('metadata',g.metadata,'metadata_source','generated'),
    updated_at=now() FROM generated g WHERE p.id=g.id
