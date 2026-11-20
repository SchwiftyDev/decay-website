# Assumptions

Every unverified assumption lives here. A foundation built on an unstated
assumption is a liability.

| # | Assumption | Why it matters | Verification |
| --- | --- | --- | --- |
| A-01 | The directory is the sole issuer of join tokens and launch codes. | W16 and F-22 depend on it. | Open decision 3 with the directory owner. |
| A-02 | The Platform Data Actor exposes typed, idempotent command endpoints. | W8 and F-11. | Contract tests against the Actor before launch. |
| A-03 | Browsers used by the audience support `__Host-` cookies and modern CSP. | F-03, F-04. | Supported-browser matrix, human sign-off. |
| A-04 | The site's database can be a separate, smaller Postgres from the platform substrate. | W7 and open decision 4. | Infrastructure review. |
| A-05 | Age-band values arrive from a legal-reviewed age-assurance service. | F-13. | Legal matrix and vendor review. |
| A-06 | A human will sign the visual baseline before launch. | W2, W29. | `spec/ratifications.toml` non-empty. |
| A-07 | The static-only degradation rung can serve download, docs and status without Postgres. | W35. | Blocking test and quarterly drill. |
| A-08 | No product surface is mounted in this foundation; `/` is a navigational shell with an empty content surface. | Prevents accidental launch while the chrome is reviewed. | The public router mounts only `/`, assets and probes; noindex is on. |
| A-09 | Rust 1.85+ with edition 2024 is available on build hosts. | Build reproducibility. | `rust-toolchain.toml` and CI. |
| A-10 | Real-user measurement will be first-party and privacy-minimal. | W32. | Design review before any field metric is enabled. |

If an assumption becomes false, the change that discovers it updates this file
and the affected requirement in the same commit.
