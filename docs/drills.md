# Hardening drills

These are the drills A8 names. Each is a command with an expected observation, so a drill is a measurement rather than a
rehearsal. Run them before a release that touches credentials, sessions, presence or analytics.

## 1. Planted-token drill

A secret is placed in every credential type and in an audit payload. No sink may contain it afterwards.

```sh
cargo test -p decay-web --test redaction
cargo test -p decay-web --lib telemetry::audit
```

Expected: the credential test fails if any `Debug` output contains the planted value, and the audit test fails if the
payload hash was computed over an unscrubbed value. The audit chain test also proves a tampered payload breaks
verification.

## 2. Revoked-device drill

A device is approved, used once, revoked, and used again.

```sh
cargo test -p decay-web --lib f10_a_revoked_device_fails_the_next_call
```

Expected: the same refresh token resolves the account before revocation and resolves nothing on the very next call.
Reuse of a spent token also revokes the whole chain (`f10_...reuse...`).

## 3. Small-cell drill

A three-player day must not become a public cell, and the complement must be hidden as well.

```sh
cargo test -p decay-web --lib f12_a_small_day_is_suppressed_with_a_complement
```

Expected: the three-player cell and the largest cell are both `None`; the remaining cells still read.

## 4. Restore drill (pending, P10)

The restore drill is dated and sized against a real backup, and it stays pre-account by design (P10). It is not simulated
here: a fake restore would be the one drill that could pass while losing data.
