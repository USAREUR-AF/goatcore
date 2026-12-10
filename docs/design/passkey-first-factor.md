# Passkeys as the first factor

| Field | Value |
|---|---|
| Status | **Built in part.** Built: the role variables `ory_kratos_passwordless`, `ory_kratos_password_enabled` and `ory_self_service_recovery`, the configuration and identity schema they render, the role's two refusals before passwords go off, the render check and the probe of §3. Every other row of §5 is designed, not built. No goatnet has turned it on |
| Decision | ADR 1319 decision 11 (proposed, goatcore #3145) |
| Companions | [`identity-access-and-onboarding-reference.md`](identity-access-and-onboarding-reference.md) (the credential planes); [`phoenix-import.md`](phoenix-import.md) (the re-bind a rebuild uses) |
| Audience | Whoever turns this on for a goatnet, whoever builds the remaining rows, and reviewers of the `ory` role |

## 1. What changes for a person

**Plain.** A person signs in with a passkey alone: no password. A person who has no passkey yet is given a
single-use recovery code by their sponsor, in person or over a channel outside the goatnet; the code signs
them in once and opens the settings page, where they register a passkey. Losing every passkey is handled
the same way, with a second person approving the code. Nobody sets or resets a password, and there is no
recovery by email.

**Detail.** With `ory_kratos_passwordless: true` the `ory` role renders
`selfservice.methods.webauthn.config.passwordless: true` in `kratos.yaml`
(`ops/ansible/roles/ory/templates/ory/kratos.yaml.j2`). The login page then offers the WebAuthn method on
the email identifier (`webauthn.identifier` in `identity-schema.json.j2`). The same setting turns the
recovery flow on with the `code` strategy and the `code` method, whatever `ory_recovery_enabled` says,
because enrolment and re-binding both use an admin-minted recovery code (`POST /admin/recovery/code`,
which goat-id-console's recovery-link button already calls). It also renders the identity schema's email
trait without a recovery address (`identity-schema.json.j2`), so the self-service recovery page has
nowhere to send a code; `ory_self_service_recovery: false` does the same on a goatnet that keeps
passwords.

## 2. Turning it on for a goatnet

All three variables default to the sign-in every goatnet runs today: `ory_kratos_passwordless: false`,
`ory_kratos_password_enabled: true`, `ory_self_service_recovery: true`. A goatnet changes only when its
own overlay sets them, and the change climbs the release ladder from the dev goatnet upward.

| Step | Overlay sets | Effect |
|---|---|---|
| 1 | `ory_kratos_passwordless: true` | Passkeys sign in alone; recovery by email stops. Passwords still work, so a person who has only a password signs in and registers a passkey. A WebAuthn credential registered before this step is a second factor (`is_passwordless` false) and does not sign in alone, so every person registers a passkey after it |
| 2 | `ory_kratos_password_enabled: false`, once every person has a passwordless passkey | Kratos accepts no password |

Before step 2 renders anything, the role refuses (`tasks/main.yml`, "Refuse passwords off while passkeys
are not a first factor", and the two "Passwords off" tasks):

- without step 1, since Kratos would then offer no first factor;
- while `files/ory-passkey-gaps.py`, reading the running Kratos's admin API, lists any active identity
  with no passwordless WebAuthn credential. The refusal names each one. A person missed later (created
  after the check without completing enrolment) cannot sign in and returns by a recovery code;
- when that API cannot be read: passwords are turned off on a running goatnet, after enrolment.

## 3. Measured

`ops/ansible/roles/ory/tests/passwordless-probe/run.sh` starts the role's pinned image (`ory_kratos_image`,
`goat-ory-kratos-fips`) on SQLite with passkeys as the first factor and passwords off, once with the
schema's recovery address and once without, and runs `probe.py` beside it. It does not run goat's
self-service UI and cannot register a passkey, which needs a browser and an authenticator.

Measured on 2026-12-10 against `ghcr.io/usareur-af/goat-ory-kratos-fips:sha-5e257e9` (Kratos v1.3.1, the
role's pin), `run.sh 420`:

| Case | Schema with a recovery address | Schema without one |
|---|---|---|
| Recovery addresses on a new identity | 1 | 0 |
| Browser login flow groups | `default`, `webauthn` | `default`, `webauthn` |
| Admin recovery code (`expires_in: 24h`) minted for an identity with no credential | yes | yes |
| The code signs that identity in | yes | yes |
| Its settings flow offers `webauthn_register` / a `password` group | yes / no | yes / no |
| Self-service recovery submitted for the identity's email: courier messages queued | 1 | 0 |
| State after 420 s of an identity with no credential, and of one with a password only | — | both `active` |
| `files/ory-passkey-gaps.py` against it | exit 1, both listed | exit 1, both listed |

So the admin recovery code needs no recovery address, and without one the self-service page sends
nothing. The deactivation the template's earlier comment recorded did not occur on this image within
seven minutes.

## 4. Recovery codes

A recovery code is the one way into an account without a passkey, so ADR 1319 decision 11 sets rules for
minting one: an explicit 24-hour `expires_in` (`ory_recovery_lifespan`); a record of every mint (minter,
subject, time, expiry, reason, approver) in an append-only table that replicates with the identity; a
notice to the subject's address of record that carries no code; a second person for a re-bind of an
existing account and for any administrator; handover in person or over a channel outside the goatnet;
and the sessions the code opened revoked once the passkey is registered, or after one hour without one.

## 5. What is built and what is not

| Part | State |
|---|---|
| `ory_kratos_passwordless`, `ory_kratos_password_enabled`, `ory_self_service_recovery`; the configuration, recovery flow and identity schema they render | built |
| The refusals before passwords go off, including `files/ory-passkey-gaps.py` against the running Kratos | built; `tests/test_ory_passkey_gaps.py` covers the script against a stand-in API |
| `ops/ci/check-kratos-config-renders.sh` renders every goatnet a second time with passkeys only and passwords off, and Kratos must accept it | built |
| `tests/test_kratos_passwordless_render.py`: the defaults render today's sign-in and schema; each variable renders its keys | built |
| `tests/passwordless-probe/`: the probe of §3 | built |
| The recovery-code rules of §4 in goat-id-console | designed, not built |
| Deleting stored password hashes after step 2: a write at each identity's owner site (ADR 1205 D6) of every `password` credential row and its identifiers, carried to every site by replication, since `public.identity_credentials` replicates (`ory-narrow-repset` defaults) | designed, not built |
| Bootstrap administrators created without a password, given a recovery code instead (`tasks/bootstrap-admin.yml` generates a password today) | designed, not built |
| goat-id-console onboarding hands a recovery code as the first sign-in, never a password | designed, not built |
| The enrolment ceremony record and the attestation request for hardware authenticators (ADR 1319 decision 4) | designed, not built |
