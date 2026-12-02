# Lab only: a blank UEFI VM (OVMF, empty disk, no boot media) on the container's network.
FROM ubuntu:24.04@sha256:24737cef17f4e22b1977df7d9a05e77c4e28b7da5b8911f8d8ccda136bf3573c
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      qemu-system-x86 qemu-utils ovmf iproute2 >/dev/null && rm -rf /var/lib/apt/lists/*
COPY blank-vm.sh /blank-vm.sh
ENTRYPOINT ["bash", "/blank-vm.sh"]
