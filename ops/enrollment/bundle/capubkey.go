package bundle

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"fmt"
	"os"
)

// LoadCAPublicKeyPEM reads the CA trust anchor that signs enrollment bundles
// from a PEM file. It accepts the raw SPKI PUBLIC KEY that `ca-init
// --gen-root-pubkey` writes (ops/enrollment/public-keys/<ca-id>.pem) or the
// X.509 CERTIFICATE the same root is wrapped in for TLS use
// (ops/enrollment/ca/dev/root-cert.pem). The key must be ECDSA P-256.
func LoadCAPublicKeyPEM(path string) (*ecdsa.PublicKey, error) {
	pemBytes, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	block, _ := pem.Decode(pemBytes)
	if block == nil {
		return nil, fmt.Errorf("no PEM block in %s", path)
	}
	switch block.Type {
	case "PUBLIC KEY":
		pub, err := parseSPKIECDSAP256(block.Bytes)
		if err != nil {
			return nil, fmt.Errorf("parse ECDSA P-256 pubkey: %w", err)
		}
		return pub, nil
	case "CERTIFICATE":
		cert, err := x509.ParseCertificate(block.Bytes)
		if err != nil {
			return nil, fmt.Errorf("parse X.509 certificate: %w", err)
		}
		pub, ok := cert.PublicKey.(*ecdsa.PublicKey)
		if !ok {
			return nil, fmt.Errorf("certificate at %s does not carry an ECDSA public key (got %T)", path, cert.PublicKey)
		}
		if pub.Curve != elliptic.P256() {
			return nil, fmt.Errorf("certificate at %s carries ECDSA pubkey on wrong curve (got %s, want P-256)", path, pub.Curve.Params().Name)
		}
		return pub, nil
	default:
		return nil, fmt.Errorf("expected PUBLIC KEY or CERTIFICATE block at %s, got %q", path, block.Type)
	}
}

// parseSPKIECDSAP256 parses a SubjectPublicKeyInfo DER blob and returns the
// contained ECDSA P-256 public key; ca-init writes pubkeys with
// x509.MarshalPKIXPublicKey.
func parseSPKIECDSAP256(der []byte) (*ecdsa.PublicKey, error) {
	pub, err := x509.ParsePKIXPublicKey(der)
	if err != nil {
		return nil, err
	}
	ec, ok := pub.(*ecdsa.PublicKey)
	if !ok {
		return nil, fmt.Errorf("not an ECDSA public key (got %T)", pub)
	}
	if ec.Curve.Params().Name != "P-256" {
		return nil, errors.New("ECDSA public key is not P-256")
	}
	return ec, nil
}
