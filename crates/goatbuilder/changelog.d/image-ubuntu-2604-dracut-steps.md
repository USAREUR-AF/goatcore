---
heading: For someone deploying
title: "Added: the Pi builder's Ubuntu 26.04 encryption and FIPS steps on dracut"
---

`ops/rpi-base-image/dracut/` holds the Raspberry Pi 5 builder's steps 03 and
05 and the in-place encryption helper for Ubuntu 26.04, whose image builds its
initramfs with dracut and opens LUKS with systemd-cryptsetup. After the
encryption, the next boot asks for the passphrase through systemd.
`goatbuilder image rpi5 --ubuntu 26.04` takes them. 26.04 is still refused
(GB-536) until its SSH unlock, YubiKey and Tang steps are built.
