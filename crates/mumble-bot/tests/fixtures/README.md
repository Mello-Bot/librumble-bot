# Test fixtures

Throw-away key material for tests only; none of it identifies a real server or user.

- `identity_pkcs1.pem`: the layout Mello's bot identity files use, a PKCS#1 RSA private key
  (`BEGIN RSA PRIVATE KEY`) followed by its self-signed certificate (`CN = example.org`). It is the PEM form of
  librumble's `client_rsa_pkcs1_key.der` and `client_rsa_cert.der` test fixtures.
- `other_key_pkcs8.pem`: an unrelated P-256 private key in PKCS#8 form (`BEGIN PRIVATE KEY`), used to build
  certificate/key mismatches and to check that PKCS#8 keys are accepted.
- `ca_cert.der`, `server_leaf_cert.der`, `server_leaf_key.der`, `server_renewed_cert.der`,
  `server_renewed_key.der`, `selfsigned_cert.der`, `selfsigned_key.der`: the certificates of the server trust tests
  (`tests/server_trust.rs`). A test CA signs two leaves for `127.0.0.1` (`subjectAltName = IP:127.0.0.1`): the
  leaf and a renewal of it with another key (same name, another certificate, so another pin). The self-signed leaf
  has the same name and no CA behind it. `intermediate_cert.der` is an intermediate CA signed by the test CA, and
  `chained_leaf_cert.der` / `chained_leaf_key.der` a leaf for `127.0.0.1` signed by that intermediate: presented with
  the intermediate its chain is valid, presented alone it is not, with the same pin. Certificates are DER, keys are PKCS#8 DER, all P-256, valid from
  2025-01-01 to 2125-01-01. Throw-away and non-secret.

  Made with the `openssl` command line (a tool, not a dependency), with this `ca.cnf`, an empty `index.txt` and a
  `serial` file holding `01`:

  ```ini
  [ca]
  default_ca = CA_default
  [CA_default]
  dir = .
  database = ./index.txt
  new_certs_dir = .
  serial = ./serial
  default_md = sha256
  policy = policy_any
  unique_subject = no
  copy_extensions = none
  [policy_any]
  commonName = supplied
  [req]
  distinguished_name = dn
  prompt = no
  [dn]
  CN = mumble-bot-test-ca
  [ca_ext]
  basicConstraints = critical,CA:TRUE
  keyUsage = critical,keyCertSign,cRLSign
  subjectKeyIdentifier = hash
  [leaf_ext]
  subjectAltName = IP:127.0.0.1
  basicConstraints = critical,CA:FALSE
  keyUsage = critical,digitalSignature
  extendedKeyUsage = serverAuth
  authorityKeyIdentifier = keyid
  [ss_ext]
  subjectAltName = IP:127.0.0.1
  basicConstraints = critical,CA:FALSE
  keyUsage = critical,digitalSignature
  extendedKeyUsage = serverAuth
  ```

  ```sh
  D="-startdate 20250101000000Z -enddate 21250101000000Z -batch -notext"
  openssl ecparam -name prime256v1 -genkey -noout -out ca.key
  openssl req -new -key ca.key -subj "/CN=mumble-bot-test-ca" -out ca.csr
  openssl ca -config ca.cnf -selfsign -keyfile ca.key -in ca.csr -extensions ca_ext $D -out ca.pem
  openssl x509 -in ca.pem -outform DER -out ca_cert.der
  for n in server_leaf server_renewed; do
    openssl ecparam -name prime256v1 -genkey -noout -out $n.ec.key
    openssl pkcs8 -topk8 -nocrypt -in $n.ec.key -outform DER -out ${n}_key.der
    openssl req -new -key $n.ec.key -subj "/CN=127.0.0.1" -out $n.csr
    openssl ca -config ca.cnf -cert ca.pem -keyfile ca.key -in $n.csr -extensions leaf_ext $D -out $n.pem
    openssl x509 -in $n.pem -outform DER -out ${n}_cert.der
  done
  openssl ecparam -name prime256v1 -genkey -noout -out ss.ec.key
  openssl pkcs8 -topk8 -nocrypt -in ss.ec.key -outform DER -out selfsigned_key.der
  openssl req -new -key ss.ec.key -subj "/CN=127.0.0.1" -out ss.csr
  openssl ca -config ca.cnf -selfsign -keyfile ss.ec.key -in ss.csr -extensions ss_ext $D -out ss.pem
  openssl x509 -in ss.pem -outform DER -out selfsigned_cert.der
  openssl ecparam -name prime256v1 -genkey -noout -out ica.ec.key
  openssl req -new -key ica.ec.key -subj "/CN=mumble-bot-test-intermediate" -out ica.csr
  openssl ca -config ca.cnf -cert ca.pem -keyfile ca.key -in ica.csr -extensions ca_ext $D -out ica.pem
  openssl x509 -in ica.pem -outform DER -out intermediate_cert.der
  openssl ecparam -name prime256v1 -genkey -noout -out il.ec.key
  openssl pkcs8 -topk8 -nocrypt -in il.ec.key -outform DER -out chained_leaf_key.der
  openssl req -new -key il.ec.key -subj "/CN=127.0.0.1" -out il.csr
  openssl ca -config ca.cnf -cert ica.pem -keyfile ica.ec.key -in il.csr -extensions leaf_ext $D -out il.pem
  openssl x509 -in il.pem -outform DER -out chained_leaf_cert.der
  ```
