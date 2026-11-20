# Website threat model

Status: **draft, awaiting human ratification.** This is the threat model the
foundation is built against. It is not a claim that the product is safe.

## Assets

- Platform signing keys, join-token keys and directory keys. These must never
  exist in the web tier.
- Web session tokens and recovery state. A takeover is account loss.
- Creator payout and balance views. The web displays them; the Platform Data
  Actor owns them.
- Minors' data and any content that can reach them.
- The audit chain, spec signatures and the deploy manifest.

## Trust boundaries

1. Browser to edge. Everything in a request is hostile: headers, cookies,
   paths, multipart bodies, Accept-Language, forwarded addresses.
2. Web tier to Platform Data Actor. The website is an untrusted client with a
   service identity; responses are typed and never trusted for authorization
   decisions made elsewhere.
3. Web tier to Postgres. The app role cannot run DDL and cannot read platform
   ledgers because they do not exist here.
4. Web tier to key custody. The web role may request a token; it may not mint
   one or read private key material.
5. Web tier to user-supplied URLs. All egress goes through a credential-free
   proxy that re-checks resolved addresses at connect time.
6. Staff to product data. Staff use a separate origin, phishing-resistant MFA,
   just-in-time access and four-eyes approval for destructive or financial acts.

## Adversaries

- Unauthenticated internet attackers: scanners, credential stuffers, bots.
- Authenticated abusers: stolen sessions, recovery social engineering, payout
  fraud, content evasion.
- Malicious creators: XSS payloads, image polyglots, SSRF probes, forged
  manifests.
- Insiders and support staff: accidental disclosure, privilege misuse.
- Supply-chain attackers: typosquatted crates, compromised build hosts.
- Platforms and upstreams: DNS, CAs, cloud, volumetric DDoS.

## Highest-severity scenarios

| Scenario | Foundation control | Remaining work |
| --- | --- | --- |
| Web compromise mints join tokens | No signing key config exists; token requests are outbound only (F-22) | KMS/HSM role separation and rotation drill |
| Email-only takeover of a passkey account | Recovery state machine refuses weaker factors (F-07) | TLA+ model, support red-team |
| Browser session theft | Opaque hashed tokens, `__Host-` cookie, bounded cache, revocation (F-04) | Session state proof and revocation-SLA test |
| CSRF on a money command | Session-bound signed double-submit token (F-05) | Coverage on every state-changing route |
| Clickjacking / XSS / third-party script | Strict CSP, one budgeted first-party script, compiled templates, static lint (F-03, F-15, F-19) | DAST and an XSS corpus |
| Uploaded image or description attacks staff or players | Quarantine, no auto-publish, signed decisions (F-13) | Re-encoder, parser fuzzing, human review |
| SSRF through creator-supplied URL | Egress policy denies internal ranges and unsafe schemes (F-21) | Proxy with DNS re-check and network policy |
| Web owns a balance and drifts | No ledger tables; data accessor seam (F-11) | Reconciliation job against the Actor |
| Deploy of unreviewed code | Signed manifest gate, empty ratifications fail closed (F-20) | Real signatures, canary and rollback drills |
| Shared-NAT users locked out | Layered keys and generous per-IP limits (F-17) | Attack harness measuring false positives |
| Website outage stops a running game | Site is never in a session path; static-only rung (F-18) | Quarterly failover drill |

## Explicit non-goals

- Proving the spec is correct. Humans must ratify it.
- Protecting against a compromised operating system, browser or CA.
- Stopping a determined insider with valid break-glass access; audit and
  four-eyes make it visible, not impossible.
- Replacing the engine's own trust and notary model. The website relays; it
  does not decide.

## Open questions

Tracked in `spec/open-decisions.md`. None may be resolved by accident in code.
