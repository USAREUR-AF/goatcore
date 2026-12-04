#!/bin/sh
# goat-unlock: the only command an SSH login to the initramfs runs (dropbear
# -c, and command= in authorized_keys). It answers systemd-cryptsetup's
# passphrase prompt from this terminal: systemd-tty-ask-password-agent
# --query, the unlock dracut-sshd documents for a systemd initramfs. The
# operator types the passphrase once and boot continues. The console's own
# prompt stays: whichever answer comes first is used.
#
# It waits up to 120 s for the prompt (the login may come before cryptsetup
# asks), then answers each request while one is pending: a wrong passphrase
# makes systemd-cryptsetup ask again, up to its tries.

ASK=/run/systemd/ask-password

pending() {
    for f in "$ASK"/ask.*; do
        [ -e "$f" ] && return 0
    done
    return 1
}

waited=0
until pending; do
    if [ "$waited" -ge 120 ]; then
        echo "goat-unlock: no passphrase request after 120 s; nothing to unlock" >&2
        exit 1
    fi
    sleep 1
    waited=$((waited + 1))
done

rounds=0
while [ "$rounds" -lt 10 ]; do
    systemd-tty-ask-password-agent --query
    rounds=$((rounds + 1))
    # After a wrong passphrase systemd-cryptsetup asks again once its key
    # check fails: wait up to 10 s for that before calling it answered.
    i=0
    while ! pending && [ "$i" -lt 10 ]; do
        sleep 1
        i=$((i + 1))
    done
    if ! pending; then
        echo "goat-unlock: answered, and no further request; boot continues and this session closes"
        exit 0
    fi
done
echo "goat-unlock: a passphrase request is still pending after 10 answers; log in again or use the console" >&2
exit 1
