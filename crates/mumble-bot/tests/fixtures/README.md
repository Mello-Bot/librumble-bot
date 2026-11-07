# Test fixtures

Throw-away key material for tests only; none of it identifies a real server or user.

- `identity_pkcs1.pem`: the layout Mello's bot identity files use, a PKCS#1 RSA private key
  (`BEGIN RSA PRIVATE KEY`) followed by its self-signed certificate (`CN = example.org`). It is the PEM form of
  librumble's `client_rsa_pkcs1_key.der` and `client_rsa_cert.der` test fixtures.
- `other_key_pkcs8.pem`: an unrelated P-256 private key in PKCS#8 form (`BEGIN PRIVATE KEY`), used to build
  certificate/key mismatches and to check that PKCS#8 keys are accepted.
