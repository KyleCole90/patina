#!/bin/sh
set -e
mkdir -p /etc/w25/certs /var/lib/openldap/w25 /run/openldap
cd /etc/w25/certs
if [ ! -f server.crt ]; then
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.crt -not_before 20250101000000Z -not_after 20350101000000Z -subj "/CN=W25 Test CA" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=${LDAP_HOSTNAME:-w25-ldap-5}" 2>/dev/null
  printf "subjectAltName=DNS:${LDAP_HOSTNAME:-w25-ldap-5}\n" > ext.cnf
  openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -out server.crt -not_before 20250101000000Z -not_after 20350101000000Z -extfile ext.cnf 2>/dev/null
  chmod 644 server.key
fi
if [ ! -f /var/lib/openldap/w25/data.mdb ]; then
  slapadd -f /etc/w25/slapd.conf -l /etc/w25/seed.ldif
fi
exec slapd -d 0 -f /etc/w25/slapd.conf -h "ldap:/// ldaps:///"
