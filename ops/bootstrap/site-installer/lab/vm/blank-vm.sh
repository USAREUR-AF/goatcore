#!/usr/bin/env bash
# Lab only: bridge the container's eth0 to a tap, then run a blank UEFI VM on it.
# MAC is the VM's NIC address; USB_ARGS optionally attaches a virtual USB stick.
set -eu
ip addr flush dev eth0
ip link add br0 type bridge
ip link set eth0 master br0
ip link set br0 up
ip tuntap add tap0 mode tap
ip link set tap0 master br0
ip link set tap0 up
mkdir -p /out
cp /usr/share/OVMF/OVMF_VARS_4M.fd /out/vars.fd
qemu-img create -q -f qcow2 /out/disk.qcow2 20G
# shellcheck disable=SC2086 # USB_ARGS is a list of arguments
exec qemu-system-x86_64 -enable-kvm -machine q35 -cpu host -m 16384 -smp 4 \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=/out/vars.fd \
  -drive if=virtio,format=qcow2,file=/out/disk.qcow2 \
  -netdev tap,id=n0,ifname=tap0,script=no,downscript=no \
  -device virtio-net-pci,netdev=n0,mac="$MAC",romfile= \
  ${USB_ARGS:-} \
  -display none -serial file:/out/serial.log -monitor none
