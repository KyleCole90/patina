FROM alpine:3
RUN apk add --no-cache openldap openldap-back-mdb openldap-clients openldap-overlay-all openssl
COPY slapd.conf seed.ldif start.sh /etc/w25/
RUN chmod +x /etc/w25/start.sh
EXPOSE 389 636
CMD ["/etc/w25/start.sh"]
