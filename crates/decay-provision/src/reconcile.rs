//! The reconcile: compare the topology with the account, then make them agree.
//!
//! **Why plan and apply are separate.** An apply that computes its own work cannot be reviewed, and a
//! drift check that writes cannot be run on a schedule. `plan` fetches, compares and prints; `apply`
//! performs exactly the plan it was given. The pair is idempotent by construction: after an apply, a
//! second plan is empty.
//!
//! **What a delete needs.** Cloudflare's zone is shared with Email Routing, the Pages project and the
//! design site. A reconciler that deletes anything not in its document would take the mail rail with
//! it. Deletion is therefore bounded twice: the topology lists the names, kinds and scripts it owns,
//! and `--prune` must also be asked for on the command line. A leftover outside those bounds is
//! reported as a note, never touched.
//!
//! **Secrets are write-only.** Cloudflare does not return a secret's value, so drift cannot be
//! detected for `ORIGIN_SECRET`. The plan says so and writes it on every apply; the verification that
//! it matches is a live request through the edge, which is what the site's own pages are.
//!
//! @requirements F-24

use crate::cloudflare::Client;
use crate::providers::Fault;
use crate::topology::{RouteSpec, Topology};

/// What a change acts on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// A DNS record.
    Dns,
    /// A Worker route.
    Route,
    /// An R2 bucket.
    Bucket,
    /// A bucket's lifecycle rules.
    Lifecycle,
    /// A bucket's custom domain.
    CustomDomain,
    /// A Worker secret.
    Secret,
}

impl Family {
    /// The word the plan prints.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::Route => "route",
            Self::Bucket => "bucket",
            Self::Lifecycle => "lifecycle",
            Self::CustomDomain => "custom domain",
            Self::Secret => "secret",
        }
    }
}

/// What a change does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// The resource is absent.
    Create,
    /// The resource exists with different content.
    Update,
    /// The resource is a leftover inside the prune bound.
    Delete,
    /// The resource is write-only and is written on every apply.
    Write,
}

impl Action {
    /// The word the plan prints.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Write => "write",
        }
    }
}

/// One difference between the account and the topology.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    /// What it acts on.
    pub family: Family,
    /// What it does.
    pub action: Action,
    /// The resource's name, pattern or hostname.
    pub target: String,
    /// Why, in a sentence.
    pub detail: String,
    /// The id of the resource a change edits or deletes, when there is one.
    pub id: Option<String>,
}

impl Change {
    /// One line for a terminal or a page.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "{:<14} {:<7} {} — {}",
            self.family.label(),
            self.action.label(),
            self.target,
            self.detail
        )
    }
}

/// The work an apply would do.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// The changes, in a stable order.
    pub changes: Vec<Change>,
    /// Things the operator should know that are not changes.
    pub notes: Vec<String>,
}

impl Plan {
    /// Whether the account already matches.
    ///
    /// A `Write` change is a secret, which Cloudflare never returns, so it can neither confirm nor
    /// deny that the account agrees. It is excluded here and written on every apply instead.
    #[must_use]
    pub fn agrees(&self) -> bool {
        self.changes
            .iter()
            .all(|change| change.action == Action::Write)
    }

    /// The secrets an apply will write.
    #[must_use]
    pub fn writes(&self) -> usize {
        self.changes
            .iter()
            .filter(|change| change.action == Action::Write)
            .count()
    }
}

/// What an apply did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Changes performed, as their plan lines.
    pub done: Vec<String>,
    /// Changes refused, as their plan line and the API's reason.
    pub failed: Vec<String>,
}

impl Report {
    /// Whether every change landed.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Fetch the account and compare it with the topology.
///
/// # Errors
/// Returns the first API refusal: a token that cannot read is not a plan that happens to be empty.
pub async fn plan(client: &Client, topology: &Topology, prune: bool) -> Result<Plan, Fault> {
    let mut plan = Plan::default();
    plan_dns(client, topology, prune, &mut plan).await?;
    plan_routes(client, topology, prune, &mut plan).await?;
    plan_storage(client, topology, &mut plan).await?;
    plan_secrets(topology, &mut plan);
    Ok(plan)
}

async fn plan_dns(
    client: &Client,
    topology: &Topology,
    prune: bool,
    plan: &mut Plan,
) -> Result<(), Fault> {
    let records = client.dns_records().await?;
    for desired in &topology.dns {
        let existing = records
            .iter()
            .find(|record| record.name == desired.name && record.kind == desired.kind);
        match existing {
            Some(record)
                if record.content != desired.content || record.proxied != desired.proxied =>
            {
                plan.changes.push(Change {
                    family: Family::Dns,
                    action: Action::Update,
                    target: desired.name.clone(),
                    detail: format!(
                        "{} -> {} (proxied {})",
                        record.content, desired.content, desired.proxied
                    ),
                    id: Some(record.id.clone()),
                });
            }
            Some(_) => {}
            None => plan.changes.push(Change {
                family: Family::Dns,
                action: Action::Create,
                target: desired.name.clone(),
                detail: format!("{} {}", desired.kind, desired.content),
                id: None,
            }),
        }
    }
    for record in &records {
        let named = topology
            .prune
            .dns_names
            .iter()
            .any(|name| name == &record.name);
        let kind = topology
            .prune
            .dns_kinds
            .iter()
            .any(|owned| owned.eq_ignore_ascii_case(&record.kind));
        let wanted = topology
            .dns
            .iter()
            .any(|desired| desired.name == record.name && desired.kind == record.kind);
        if !named || !kind || wanted {
            continue;
        }
        if prune {
            plan.changes.push(Change {
                family: Family::Dns,
                action: Action::Delete,
                target: format!("{} {}", record.name, record.kind),
                detail: format!("{} is not in the topology", record.content),
                id: Some(record.id.clone()),
            });
        } else {
            plan.notes.push(format!(
                "{} {} is a leftover; rerun with --prune to remove it",
                record.name, record.kind
            ));
        }
    }
    Ok(())
}

async fn plan_routes(
    client: &Client,
    topology: &Topology,
    prune: bool,
    plan: &mut Plan,
) -> Result<(), Fault> {
    let routes = client.routes().await?;
    for desired in &topology.route {
        match routes.iter().find(|route| route.pattern == desired.pattern) {
            Some(route) if route.script.as_deref() == Some(desired.script.as_str()) => {}
            Some(route) => plan.changes.push(Change {
                family: Family::Route,
                action: Action::Update,
                target: desired.pattern.clone(),
                detail: format!(
                    "points at {} instead of {}",
                    route.script.as_deref().unwrap_or("no script"),
                    desired.script
                ),
                id: Some(route.id.clone()),
            }),
            None => plan.changes.push(Change {
                family: Family::Route,
                action: Action::Create,
                target: desired.pattern.clone(),
                detail: format!("{} on {}", desired.script, topology.zone),
                id: None,
            }),
        }
    }
    for route in &routes {
        let owned = route.script.as_deref().is_some_and(|script| {
            topology
                .prune
                .worker_scripts
                .iter()
                .any(|name| name == script)
        });
        let wanted = topology
            .route
            .iter()
            .any(|desired| desired.pattern == route.pattern);
        if !owned || wanted {
            continue;
        }
        if prune {
            plan.changes.push(Change {
                family: Family::Route,
                action: Action::Delete,
                target: route.pattern.clone(),
                detail: String::from("not in the topology"),
                id: Some(route.id.clone()),
            });
        } else {
            plan.notes.push(format!(
                "route {} is a leftover; rerun with --prune to remove it",
                route.pattern
            ));
        }
    }
    Ok(())
}

async fn plan_storage(client: &Client, topology: &Topology, plan: &mut Plan) -> Result<(), Fault> {
    let buckets = client.buckets().await?;
    for desired in &topology.bucket {
        if !buckets.iter().any(|bucket| bucket.name == desired.name) {
            plan.changes.push(Change {
                family: Family::Bucket,
                action: Action::Create,
                target: desired.name.clone(),
                detail: String::from("absent"),
                id: None,
            });
        }
        if !desired.lifecycle.is_empty() {
            let actual = client.lifecycle(&desired.name).await?;
            let mut wanted = desired.lifecycle.clone();
            wanted.sort_by(|left, right| left.prefix.cmp(&right.prefix));
            let mut current = actual;
            current.sort_by(|left, right| left.prefix.cmp(&right.prefix));
            if wanted != current {
                plan.changes.push(Change {
                    family: Family::Lifecycle,
                    action: Action::Update,
                    target: desired.name.clone(),
                    detail: describe_lifecycle(&wanted),
                    id: None,
                });
            }
        }
        for domain in &desired.custom_domain {
            let bound = client.custom_domains(&desired.name).await?;
            if !bound.iter().any(|candidate| &candidate.domain == domain) {
                plan.changes.push(Change {
                    family: Family::CustomDomain,
                    action: Action::Create,
                    target: domain.clone(),
                    detail: format!("on {}", desired.name),
                    id: None,
                });
            }
        }
    }
    Ok(())
}

fn plan_secrets(topology: &Topology, plan: &mut Plan) {
    for secret in &topology.secret {
        plan.changes.push(Change {
            family: Family::Secret,
            action: Action::Write,
            target: format!("{}/{}", secret.script, secret.name),
            detail: format!("write-only: every apply sets it from {}", secret.from_env),
            id: None,
        });
        plan.notes.push(format!(
            "{}/{} cannot be read back, so drift is proven by a live request, not by this plan",
            secret.script, secret.name
        ));
    }
}

/// Perform a plan.
///
/// # Errors
/// Refusals are collected in the report so one failing record does not hide the rest. A caller's own
/// mistake (a secret whose environment variable has no value) is not returned here either: it is a
/// failed change with its reason, which is what the operator needs to see.
pub async fn apply(
    client: &Client,
    topology: &Topology,
    plan: &Plan,
    // `+ Sync`: this future is awaited inside an axum handler, and a trait object that is not `Sync`
    // cannot be held across an await point in a `Send` future.
    secrets: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Report, Fault> {
    let mut report = Report::default();
    for change in &plan.changes {
        match perform(client, topology, change, secrets).await {
            Ok(()) => report.done.push(change.line()),
            Err(error) => report.failed.push(format!("{} — {error}", change.line())),
        }
    }
    Ok(report)
}

async fn perform(
    client: &Client,
    topology: &Topology,
    change: &Change,
    secrets: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<(), Fault> {
    match change.family {
        Family::Dns => perform_dns(client, topology, change).await,
        Family::Route => perform_route(client, topology, change).await,
        Family::Bucket | Family::Lifecycle | Family::CustomDomain => {
            perform_storage(client, topology, change).await
        }
        Family::Secret => perform_secret(client, topology, change, secrets).await,
    }
}

async fn perform_dns(client: &Client, topology: &Topology, change: &Change) -> Result<(), Fault> {
    match change.action {
        Action::Create => {
            let record = desired_dns(topology, &change.target).ok_or_else(|| {
                Fault::Document(format!(
                    "the topology has no dns entry named {}",
                    change.target
                ))
            })?;
            client.create_dns(&record).await
        }
        Action::Update => {
            let mut record = desired_dns(topology, &change.target).ok_or_else(|| {
                Fault::Document(format!(
                    "the topology has no dns entry named {}",
                    change.target
                ))
            })?;
            record.id = change.id.clone().ok_or_else(|| {
                Fault::Document(format!("cannot update {}: no id", change.target))
            })?;
            client.update_dns(&record).await
        }
        Action::Delete => match change.id.clone() {
            Some(id) => client.delete_dns(&id).await,
            None => Err(Fault::Document(String::from("a dns delete without an id"))),
        },
        Action::Write => Err(Fault::Document(String::from(
            "dns records are not write-only",
        ))),
    }
}

async fn perform_route(client: &Client, topology: &Topology, change: &Change) -> Result<(), Fault> {
    match change.action {
        Action::Create => {
            let spec = route_spec(topology, &change.target).ok_or_else(|| {
                Fault::Document(format!("the topology has no route {}", change.target))
            })?;
            client.create_route(&spec.pattern, &spec.script).await
        }
        Action::Update => {
            let spec = route_spec(topology, &change.target).ok_or_else(|| {
                Fault::Document(format!("the topology has no route {}", change.target))
            })?;
            let id = change.id.clone().ok_or_else(|| {
                Fault::Document(format!("cannot re-point {}: no id", change.target))
            })?;
            client.delete_route(&id).await?;
            client.create_route(&spec.pattern, &spec.script).await
        }
        Action::Delete => match change.id.clone() {
            Some(id) => client.delete_route(&id).await,
            None => Err(Fault::Document(String::from(
                "a route delete without an id",
            ))),
        },
        Action::Write => Err(Fault::Document(String::from("routes are not write-only"))),
    }
}

async fn perform_storage(
    client: &Client,
    topology: &Topology,
    change: &Change,
) -> Result<(), Fault> {
    match change.family {
        Family::Bucket => client.create_bucket(&change.target).await,
        Family::Lifecycle => {
            let rules = topology
                .bucket
                .iter()
                .find(|bucket| bucket.name == change.target)
                .map(|bucket| bucket.lifecycle.clone())
                .unwrap_or_default();
            client.put_lifecycle(&change.target, &rules).await
        }
        Family::CustomDomain => {
            let bucket = topology
                .bucket
                .iter()
                .find(|bucket| bucket.custom_domain.contains(&change.target))
                .ok_or_else(|| Fault::Document(format!("no bucket claims {}", change.target)))?;
            client.add_custom_domain(&bucket.name, &change.target).await
        }
        _ => Err(Fault::Document(String::from("not a storage change"))),
    }
}

async fn perform_secret(
    client: &Client,
    topology: &Topology,
    change: &Change,
    secrets: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<(), Fault> {
    let spec = topology
        .secret
        .iter()
        .find(|secret| format!("{}/{}", secret.script, secret.name) == change.target)
        .ok_or_else(|| Fault::Document(format!("no secret named {}", change.target)))?;
    let value = secrets(&spec.from_env).ok_or_else(|| {
        Fault::Document(format!(
            "{} is not set, so {}/{} cannot be written",
            spec.from_env, spec.script, spec.name
        ))
    })?;
    client
        .put_worker_secret(&spec.script, &spec.name, &value)
        .await
}

fn desired_dns(topology: &Topology, name: &str) -> Option<crate::cloudflare::DnsRecord> {
    topology
        .dns
        .iter()
        .find(|dns| dns.name == name)
        .map(|dns| crate::cloudflare::DnsRecord {
            id: String::new(),
            kind: dns.kind.clone(),
            name: dns.name.clone(),
            content: dns.content.clone(),
            proxied: dns.proxied,
        })
}

fn route_spec<'a>(topology: &'a Topology, pattern: &str) -> Option<&'a RouteSpec> {
    topology.route.iter().find(|route| route.pattern == pattern)
}

fn describe_lifecycle(rules: &[crate::cloudflare::Lifecycle]) -> String {
    rules
        .iter()
        .map(|rule| {
            if rule.expire_days == 0 {
                format!("keep {}", rule.prefix)
            } else {
                format!("delete {} after {} days", rule.prefix, rule.expire_days)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::{Action, Change, Family, Plan};

    #[test]
    fn a_plan_with_only_write_only_secrets_agrees() {
        let plan = Plan {
            changes: vec![Change {
                family: Family::Secret,
                action: Action::Write,
                target: String::from("decay-router/ORIGIN_SECRET"),
                detail: String::new(),
                id: None,
            }],
            notes: Vec::new(),
        };
        assert!(plan.agrees());
        assert_eq!(plan.writes(), 1);
    }

    #[test]
    fn any_other_change_is_drift() {
        let plan = Plan {
            changes: vec![Change {
                family: Family::Route,
                action: Action::Create,
                target: String::from("d8.ie/v1*"),
                detail: String::new(),
                id: None,
            }],
            notes: Vec::new(),
        };
        assert!(!plan.agrees());
    }
}
