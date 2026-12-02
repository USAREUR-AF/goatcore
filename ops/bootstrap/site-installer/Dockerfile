# The site installer image (docs/design/site-installer.md). One image for every site:
# every site value comes from the box file mounted at run time.
# Build from the repository root:
#   docker build -f ops/bootstrap/site-installer/Dockerfile -t site-installer .
FROM ubuntu:24.04@sha256:24737cef17f4e22b1977df7d9a05e77c4e28b7da5b8911f8d8ccda136bf3573c
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      dnsmasq python3 python3-yaml xorriso gpgv ubuntu-keyring openssl ca-certificates \
 && cd /tmp && apt-get download -qq shim-signed grub-efi-amd64-signed \
 && dpkg-deb -x shim-signed_*.deb / && dpkg-deb -x grub-efi-amd64-signed_*.deb / \
 && dpkg-deb -f shim-signed_*.deb Version > /usr/lib/shim/VERSION \
 && dpkg-deb -f grub-efi-amd64-signed_*.deb Version > /usr/lib/grub/x86_64-efi-signed/VERSION \
 && rm -f /tmp/*.deb && rm -rf /var/lib/apt/lists/* \
 && test -f /usr/lib/shim/shimx64.efi.signed.latest \
 && test -f /usr/lib/grub/x86_64-efi-signed/grubnetx64.efi.signed
COPY ops/bootstrap/site-installer/site-installer.py /opt/site-installer/site-installer.py
COPY ops/bootstrap/autoinstall/user-data-netboot.yaml /opt/site-installer/user-data-netboot.yaml
ENTRYPOINT ["python3", "/opt/site-installer/site-installer.py"]
CMD ["serve"]
