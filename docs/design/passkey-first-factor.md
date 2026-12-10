# Passkeys as the first factor

| Field | Value |
|---|---|
| Status | **Built in part.** The role variables `ory_kratos_passwordless` and `ory_kratos_password_enabled`, the Kratos configuration they render, the role's refusal of passwords off without passkeys, and the render check are built. Every other row of §4 is designed, not built. No goatnet has turned it on |
| Decision | ADR 1319 decision 11 (proposed, goatcore #3145) |
| Companions | [`identity-access-and-onboarding-reference.md`](identity-access-and-onboarding-reference.md) (the credential planes); [`phoenix-import.md`](phoenix-import.md) (the re-bind a rebuild uses) |
| Audience | Whoever turns this on for a goatnet, whoever builds the remaining rows, and reviewers of the `ory` role |

## 1. What changes for a person

**Plain.** A person signs in with a passkey alone: no password. A person who has no passkey yet is given a
single-use code by an administrator or their sponsor; the code signs them in once and opens the settings
page, where they register a passkey. Losing every passkey is handled the same way: the sponsor checks who
they are and hands them a new code. Nobody sets or resets a password.

**Detail.** With `ory_kratos_passwordless: true` the `ory` role renders
`selfservice.methods.webauthn.config.passwordless: true` in `kratos.yaml`
(`ops/ansible/roles/ory/templates/ory/kratos.yaml.j2`). The login page then offers the WebAuthn method on
the email identifier (`webauthn.identifier` in `identity-schema.json.j2`). The same setting turns the
recovery flow on with the `code` strategy and the `code` method, whatever `ory_recovery_enabled` says,
because enrolment and re-binding both use an admin-minted recovery code (`POST /admin/recovery/code`,
which goat-id-console's recovery-link button already calls).

## 2. Turning it on for a goatnet

Both variables default to the sign-in every goatnet runs today: `ory_kratos_passwordless: false`,
`ory_kratos_password_enabled: true`. A goatnet changes only when its own overlay sets them, and the change
climbs the release ladder from the dev goatnet upward.

| Step | Overlay sets | Effect |
|---|---|---|
| 1 | `ory_kratos_passwordless: true` | Passkeys sign in alone. Passwords still work, so a person who has only a password signs in and registers a passkey |
| 2 | `ory_kratos_password_enabled: false`, once every person has a passkey | Kratos accepts no password. The stored hashes are inert, and a rebuild never carries them (ADR 1237 D1) |

The role refuses step 2 without step 1 (`tasks/main.yml`, "Refuse passwords off while passkeys are not a
first factor"): Kratos would then offer no first factor.

## 3. Measured

Against `oryd/kratos:v1.3.1` with WebAuthn passwordless on and the role's identity schema shape, on a
throwaway container, 2026-12-10:

| Case | Result |
|---|---|
| Browser login flow | offers the `webauthn` group on the identifier |
| Identity created with no credential, then an admin recovery code completed | the code signs the person in; the settings flow offers `webauthn_register` |
| The same with the password method off | as above; the settings flow has no `password` group |
| Identity with no credential, and identity with a password only, left for more than 5 minutes | both stay `active` |

The template's earlier comment recorded fresh password-only identities going inactive within minutes
when passwordless was on. The last row did not reproduce that on Kratos v1.3.1 alone; a goatnet that turns
step 1 on checks the state of its imported identities after the first role run.

## 4. What is built and what is not

| Part | State |
|---|---|
| `ory_kratos_passwordless`, `ory_kratos_password_enabled`, their rendering, the recovery flow they turn on | built |
| The refusal of passwords off without passwordless | built |
| `ops/ci/check-kratos-config-renders.sh` renders every goatnet a second time with both variables set for passkeys only, and Kratos must accept it | built |
| `ops/ansible/roles/ory/tests/test_kratos_passwordless_render.py`: the defaults render today's sign-in; each variable renders its keys | built |
| Bootstrap administrators created without a password, given a recovery code instead (`tasks/bootstrap-admin.yml` generates a password today) | designed, not built |
| goat-id-console onboarding hands a recovery code as the first sign-in, never a password | designed, not built |
| The enrolment ceremony record and the attestation request for hardware authenticators (ADR 1319 decision 4) | designed, not built |
| Removing stored password hashes from `identity_credentials` after step 2 | designed, not built |
| Self-service recovery by email refused while passkeys are the first factor (with a courier configured, the recovery page sends a code by email today; ADR 1319 makes the sponsor re-bind the only recovery) | designed, not built |
