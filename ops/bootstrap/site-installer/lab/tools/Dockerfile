# Lab only: the stand-in site DHCP server, the packet capture and the operator's SSH client.
FROM ubuntu:24.04@sha256:24737cef17f4e22b1977df7d9a05e77c4e28b7da5b8911f8d8ccda136bf3573c
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      dnsmasq tcpdump openssh-client iproute2 procps curl ca-certificates >/dev/null && rm -rf /var/lib/apt/lists/*
