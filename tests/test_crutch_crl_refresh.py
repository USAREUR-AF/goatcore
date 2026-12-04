"""crutch-crl-refresh installs only a CRL issued by the offline CA the host trusts.

The script (ops/ansible/roles/goat-public-mtls-crutch/templates/crutch-crl-refresh.sh.j2)
is rendered with its paths in a temporary directory and an endpoint served from a
local file. Each case writes a CRL to the endpoint and runs the script:

  - a CRL signed by the offline root is installed (exit 0);
  - a CRL signed by the intermediate, with the intermediate on the host, is installed;
  - a CRL signed by another key is refused (exit 1) and the installed CRL is unchanged.

Run: python3 -m pytest tests/test_crutch_crl_refresh.py
"""
import datetime
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import jinja2
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

ROOT = Path(__file__).resolve().parents[1]
TEMPLATE = ROOT / "ops/ansible/roles/goat-public-mtls-crutch/templates/crutch-crl-refresh.sh.j2"
NOW = datetime.datetime.now(datetime.timezone.utc)


def name(cn):
    return x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, cn)])


def ca(cn, issuer_cn=None, issuer_key=None):
    key = ec.generate_private_key(ec.SECP256R1())
    cert = (x509.CertificateBuilder()
            .subject_name(name(cn)).issuer_name(name(issuer_cn or cn))
            .public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(NOW - datetime.timedelta(days=1))
            .not_valid_after(NOW + datetime.timedelta(days=30))
            .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
            .add_extension(x509.KeyUsage(False, False, False, False, False, True, True, False, False), critical=True)
            .sign(issuer_key or key, hashes.SHA256()))
    return key, cert


def crl(cn, key):
    c = (x509.CertificateRevocationListBuilder()
         .issuer_name(name(cn)).last_update(NOW - datetime.timedelta(minutes=1))
         .next_update(NOW + datetime.timedelta(days=1))
         .sign(key, hashes.SHA256()))
    return c.public_bytes(serialization.Encoding.PEM)


def pem(cert):
    return cert.public_bytes(serialization.Encoding.PEM)


@unittest.skipUnless(shutil.which("openssl") and shutil.which("curl"), "openssl and curl are required")
class CrlRefresh(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.root_key, self.root = ca("zagros offline root")
        self.int_key, self.intermediate = ca("zagros offline intermediate", "zagros offline root", self.root_key)
        (self.d / "root.pem").write_bytes(pem(self.root))
        self.crl_path = self.d / "crl.pem"
        self.crl_path.write_bytes(b"installed before\n")
        self.served = self.d / "served.pem"
        script = jinja2.Template(TEMPLATE.read_text()).render(
            crutch_crl_endpoint=f"file://{self.served}",
            crutch_crl_path_host=str(self.crl_path),
            crutch_offline_ca_root_path_host=str(self.d / "root.pem"),
            crutch_offline_ca_intermediate_path_host=str(self.d / "intermediate.pem"),
            crutch_crl_stale_alarm_seconds=3600,
        )
        self.script = self.d / "crutch-crl-refresh.sh"
        self.script.write_text(script)

    def run_script(self, served):
        self.served.write_bytes(served)
        return subprocess.run(["bash", str(self.script)], capture_output=True, text=True, timeout=60)

    def test_a_crl_signed_by_the_offline_root_is_installed(self):
        body = crl("zagros offline root", self.root_key)
        r = self.run_script(body)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.crl_path.read_bytes(), body)

    def test_a_crl_signed_by_the_intermediate_is_installed_when_the_host_has_it(self):
        (self.d / "intermediate.pem").write_bytes(pem(self.intermediate))
        body = crl("zagros offline intermediate", self.int_key)
        r = self.run_script(body)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.crl_path.read_bytes(), body)

    def test_a_crl_signed_by_another_key_is_refused_and_the_installed_one_kept(self):
        other = ec.generate_private_key(ec.SECP256R1())
        r = self.run_script(crl("zagros offline root", other))
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(self.crl_path.read_bytes(), b"installed before\n")
        self.assertEqual(sorted(p.name for p in self.d.glob("crl.pem.*")), [])


if __name__ == "__main__":
    unittest.main()
