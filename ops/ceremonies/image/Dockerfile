# The ceremony image: the software tokens the documented ceremonies run against
# in CI (ADR 1320). SoftHSM2 is a PKCS#11 token, swtpm a TPM 2.0. Go is the
# toolchain the enrollment commands build with, and libpcsclite-dev the PIV
# code they link, so each run builds ca-init and cert-sign from the tree it
# checks. Built in the job that uses it; never pushed.
FROM golang:1.27.5-bookworm@sha256:d4287285014a0f2664e06158c254c19ac707abbdc2120e66cf6a5b6b6d29ed8f
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      softhsm2 opensc swtpm swtpm-tools tpm2-tools openssl libpcsclite-dev \
 && rm -rf /var/lib/apt/lists/*
COPY tokens-smoke.sh /usr/local/bin/tokens-smoke.sh
RUN bash /usr/local/bin/tokens-smoke.sh
