//! The Cloudflare API, as much of it as the reconcile needs and no more.
//!
//! **Why hand-written and not the vendor SDK.** The reconcile needs fourteen endpoints of one API
//! version, all of them JSON with a result envelope. An SDK would add a large dependency tree, its
//! own error taxonomy and its own release cadence to reach the same fourteen URLs. This module keeps
//! the envelope in one place ([`Client::call`]) so every endpoint fails the same way and prints the
//! same sentence.
//!
//! **Why the zone id is resolved lazily.** A provider document names the zone (`d8.ie`), because the
//! id is an implementation detail of the account and changes if the zone is recreated. The id is
//! fetched once, then cached for the life of the process.
//!
//! @requirements F-24

use std::sync::Arc;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::providers::{Cloudflare, Fault};

/// The API origin, without a trailing slash.
const API: &str = "https://api.cloudflare.com/client/v4";

/// A Cloudflare client bound to one account and one zone.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    token: String,
    account: String,
    zone_name: String,
    zone_id: Arc<OnceCell<String>>,
}

/// A DNS record as the reconcile compares it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DnsRecord {
    /// The record id, used for update and delete.
    pub id: String,
    /// `CNAME`, `MX`, `TXT`, …
    #[serde(rename = "type")]
    pub kind: String,
    /// The fully qualified name.
    pub name: String,
    /// The target, exchange or text.
    pub content: String,
    /// Whether Cloudflare proxies it.
    #[serde(default)]
    pub proxied: bool,
}

/// A Worker route.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Route {
    /// The route id, used for delete.
    pub id: String,
    /// The pattern, e.g. `d8.ie/v1/*`.
    pub pattern: String,
    /// The script the pattern names, absent for a route Cloudflare holds without a script.
    #[serde(default)]
    pub script: Option<String>,
}

/// An R2 bucket.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Bucket {
    /// The bucket name.
    pub name: String,
}

/// An R2 custom domain.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CustomDomain {
    /// The hostname.
    pub domain: String,
    /// Whether Cloudflare serves it.
    #[serde(default)]
    pub enabled: bool,
}

/// One lifecycle rule, in the shape both the API and the topology use.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lifecycle {
    /// The key prefix the rule covers.
    pub prefix: String,
    /// Days after which an object under the prefix is deleted. Zero means never.
    pub expire_days: u32,
}

impl Client {
    /// Build a client from the provider document.
    ///
    /// # Errors
    /// Returns a sentence when the HTTP client cannot be constructed (a broken TLS backend, which is
    /// a build fault rather than a configuration one).
    pub fn new(account: &Cloudflare) -> Result<Self, Fault> {
        let http = reqwest::Client::builder()
            .user_agent("decay-provision/1")
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|error| Fault::Transport(format!("no HTTP client: {error}")))?;
        Ok(Self {
            http,
            token: account.api_token.clone(),
            account: account.account_id.clone(),
            zone_name: account.zone_name.clone(),
            zone_id: Arc::new(OnceCell::new()),
        })
    }

    /// The account id, as the API paths spell it.
    #[must_use]
    pub fn account(&self) -> &str {
        &self.account
    }

    /// The zone name the document names.
    #[must_use]
    pub fn zone_name(&self) -> &str {
        &self.zone_name
    }

    /// The token's verdict, asked with the request the reconcile needs anyway.
    ///
    /// `/user/tokens/verify` is deliberately not used: it answers 401 for an **account-owned**
    /// token, which is the kind this deployment holds, so it reported a working token as invalid on
    /// 2026-11-30. Reading the zone is both the real question ("may this token see the zone I am
    /// about to change?") and a call every apply makes.
    ///
    /// # Errors
    /// Returns the API's refusal, because a token that cannot read the zone cannot change it either.
    pub async fn verify(&self) -> Result<String, Fault> {
        self.zone_id().await
    }

    /// Resolve the zone id, once.
    ///
    /// # Errors
    /// Returns the API's refusal, or a sentence when the account holds no zone by that name.
    pub async fn zone_id(&self) -> Result<String, Fault> {
        if let Some(cached) = self.zone_id.get() {
            return Ok(cached.clone());
        }
        let path = format!("/zones?name={}", self.zone_name);
        let zones = self.call(Method::GET, &path, None).await?;
        let found = zones
            .as_array()
            .and_then(|zones| zones.first())
            .and_then(|zone| zone.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Fault::Transport(format!(
                    "the account holds no zone named {}",
                    self.zone_name
                ))
            })?
            .to_owned();
        let _ = self.zone_id.set(found.clone());
        Ok(found)
    }

    /// Every DNS record in the zone.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn dns_records(&self) -> Result<Vec<DnsRecord>, Fault> {
        let zone = self.zone_id().await?;
        let path = format!("/zones/{zone}/dns_records?per_page=200");
        let answer = self.call(Method::GET, &path, None).await?;
        let records = serde_json::from_value(answer)
            .map_err(|error| Fault::Transport(format!("dns_records: {error}")))?;
        Ok(records)
    }

    /// Create a DNS record.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn create_dns(&self, record: &DnsRecord) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        let body = serde_json::json!({
            "type": record.kind,
            "name": record.name,
            "content": record.content,
            "proxied": record.proxied,
            "ttl": 1,
        });
        self.call(
            Method::POST,
            &format!("/zones/{zone}/dns_records"),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Replace a DNS record's contents.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn update_dns(&self, record: &DnsRecord) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        let body = serde_json::json!({
            "type": record.kind,
            "name": record.name,
            "content": record.content,
            "proxied": record.proxied,
            "ttl": 1,
        });
        self.call(
            Method::PUT,
            &format!("/zones/{zone}/dns_records/{}", record.id),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Delete a DNS record.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn delete_dns(&self, id: &str) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        self.call(
            Method::DELETE,
            &format!("/zones/{zone}/dns_records/{id}"),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Every Worker route in the zone.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn routes(&self) -> Result<Vec<Route>, Fault> {
        let zone = self.zone_id().await?;
        let answer = self
            .call(Method::GET, &format!("/zones/{zone}/workers/routes"), None)
            .await?;
        serde_json::from_value(answer).map_err(|error| Fault::Transport(format!("routes: {error}")))
    }

    /// Create a Worker route.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn create_route(&self, pattern: &str, script: &str) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        let body = serde_json::json!({ "pattern": pattern, "script": script });
        self.call(
            Method::POST,
            &format!("/zones/{zone}/workers/routes"),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Delete a Worker route.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn delete_route(&self, id: &str) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        self.call(
            Method::DELETE,
            &format!("/zones/{zone}/workers/routes/{id}"),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Every R2 bucket in the account.
    ///
    /// The API wraps the list (`{"buckets": [...]}`) unlike the zone lists, which are bare arrays.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn buckets(&self) -> Result<Vec<Bucket>, Fault> {
        let answer = self
            .call(
                Method::GET,
                &format!("/accounts/{}/r2/buckets", self.account),
                None,
            )
            .await?;
        let list = answer
            .get("buckets")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        serde_json::from_value(list).map_err(|error| Fault::Transport(format!("buckets: {error}")))
    }

    /// Create an R2 bucket.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn create_bucket(&self, name: &str) -> Result<(), Fault> {
        let body = serde_json::json!({ "name": name });
        self.call(
            Method::POST,
            &format!("/accounts/{}/r2/buckets", self.account),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// The lifecycle rules on a bucket.
    ///
    /// # Errors
    /// Returns the API's refusal. A bucket with no rules answers `{"rules": []}`.
    pub async fn lifecycle(&self, bucket: &str) -> Result<Vec<Lifecycle>, Fault> {
        let answer = self
            .call(
                Method::GET,
                &format!("/accounts/{}/r2/buckets/{bucket}/lifecycle", self.account),
                None,
            )
            .await?;
        let rules = answer
            .get("rules")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rules| {
                rules
                    .iter()
                    .map(|rule| {
                        let prefix = rule
                            .get("conditions")
                            .and_then(|conditions| conditions.get("prefix"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let expire_days = rule
                            .get("deleteObjectsTransition")
                            .and_then(|transition| transition.get("condition"))
                            .and_then(|condition| condition.get("maxAge"))
                            .and_then(Value::as_u64)
                            .and_then(|seconds| u32::try_from(seconds / 86_400).ok())
                            .unwrap_or(0);
                        Lifecycle {
                            prefix,
                            expire_days,
                        }
                    })
                    .collect()
            });
        Ok(rules)
    }

    /// Replace a bucket's lifecycle rules.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn put_lifecycle(&self, bucket: &str, rules: &[Lifecycle]) -> Result<(), Fault> {
        let rules: Vec<Value> = rules
            .iter()
            .map(|rule| {
                let mut value = serde_json::json!({
                    "id": format!("decay-{}", rule.prefix.replace('/', "-")),
                    "enabled": true,
                    "conditions": { "prefix": rule.prefix },
                });
                if rule.expire_days > 0 {
                    value["deleteObjectsTransition"] = serde_json::json!({
                        "condition": { "type": "Age", "maxAge": rule.expire_days * 86_400 }
                    });
                }
                value
            })
            .collect();
        let body = serde_json::json!({ "rules": rules });
        self.call(
            Method::PUT,
            &format!("/accounts/{}/r2/buckets/{bucket}/lifecycle", self.account),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// The custom domains bound to a bucket.
    ///
    /// # Errors
    /// Returns the API's refusal.
    pub async fn custom_domains(&self, bucket: &str) -> Result<Vec<CustomDomain>, Fault> {
        let answer = self
            .call(
                Method::GET,
                &format!(
                    "/accounts/{}/r2/buckets/{bucket}/domains/custom",
                    self.account
                ),
                None,
            )
            .await?;
        let domains =
            answer
                .get("domains")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |domains| {
                    domains
                        .iter()
                        .filter_map(|domain| {
                            Some(CustomDomain {
                                domain: domain.get("domain")?.as_str()?.to_owned(),
                                enabled: domain
                                    .get("enabled")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(true),
                            })
                        })
                        .collect()
                });
        Ok(domains)
    }

    /// Bind a custom domain to a bucket.
    ///
    /// # Errors
    /// Returns the API's refusal, which names a hostname already bound elsewhere.
    pub async fn add_custom_domain(&self, bucket: &str, domain: &str) -> Result<(), Fault> {
        let zone = self.zone_id().await?;
        let body = serde_json::json!({
            "domain": domain,
            "zoneId": zone,
            "enabled": true,
        });
        self.call(
            Method::POST,
            &format!(
                "/accounts/{}/r2/buckets/{bucket}/domains/custom",
                self.account
            ),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Write one Worker secret.
    ///
    /// # Errors
    /// Returns the API's refusal. A secret is write-only: there is no read half to compare against.
    pub async fn put_worker_secret(
        &self,
        script: &str,
        name: &str,
        text: &str,
    ) -> Result<(), Fault> {
        let body = serde_json::json!({
            "name": name,
            "type": "secret_text",
            "text": text,
        });
        self.call(
            Method::PUT,
            &format!(
                "/accounts/{}/workers/scripts/{script}/secrets",
                self.account
            ),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// One call, with the envelope handled once.
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, Fault> {
        let url = format!("{API}{path}");
        let mut request = self
            .http
            .request(method, &url)
            .bearer_auth(&self.token)
            .header("accept", "application/json");
        if let Some(body) = body {
            let bytes = serde_json::to_vec(&body)
                .map_err(|error| Fault::Transport(format!("{path}: {error}")))?;
            request = request
                .header("content-type", "application/json")
                .body(bytes);
        }
        let response = request
            .send()
            .await
            .map_err(|error| Fault::Transport(format!("{path}: {error}")))?;
        let status = response.status().as_u16();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| Fault::Transport(format!("{path}: {error}")))?;
        let envelope: Value = serde_json::from_slice(&bytes).map_err(|error| {
            Fault::Transport(format!(
                "{path}: {status} and an answer that is not JSON ({error})"
            ))
        })?;
        if envelope.get("success").and_then(Value::as_bool) == Some(true) {
            return Ok(envelope.get("result").cloned().unwrap_or(Value::Null));
        }
        Err(api_fault(status, &envelope))
    }
}

/// The first error in a Cloudflare envelope, as one sentence.
fn api_fault(status: u16, envelope: &Value) -> Fault {
    let first = envelope
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first());
    Fault::Api {
        status,
        code: first
            .and_then(|error| error.get("code"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        message: first
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("the API refused the request without a message")
            .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::api_fault;
    use crate::providers::Fault;
    use serde_json::json;

    #[test]
    fn an_error_envelope_becomes_one_sentence() {
        let fault = api_fault(
            403,
            &json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}]}),
        );
        assert_eq!(
            fault.to_string(),
            "cloudflare 403: Authentication error (code 10000)"
        );
        assert!(matches!(fault, Fault::Api { status: 403, .. }));
    }

    #[test]
    fn an_envelope_without_errors_still_says_something() {
        let fault = api_fault(500, &json!({"success": false}));
        assert!(fault.to_string().contains("without a message"));
    }
}
