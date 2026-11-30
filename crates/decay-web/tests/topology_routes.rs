//! The zone's route list must equal the origin's own answer to "what is dynamic?".
//!
//! `http::edge::DYNAMIC_PREFIXES` is what the origin refuses to serve without an edge signature, and
//! `deploy/cloudflare/topology.toml` is what the reconcile creates in the zone. If the two disagree,
//! a path is either routed to a Worker that will not answer (a 404 on a working page) or proxied to
//! an origin that does not own it. Neither failure is visible from a unit test of either side, so the
//! pair is checked here, once, against the file the deploy actually reads.

use std::collections::BTreeSet;

use decay_web::http::edge::DYNAMIC_PREFIXES;

const TOPOLOGY: &str = include_str!("../../../deploy/cloudflare/topology.toml");

fn topology() -> Result<toml::Value, toml::de::Error> {
    toml::from_str(TOPOLOGY)
}

#[test]
fn the_router_routes_are_exactly_the_dynamic_prefixes() {
    let topology = topology();
    assert!(
        topology.is_ok(),
        "topology.toml: {:?}",
        topology.as_ref().err()
    );
    let Ok(topology) = topology else { return };
    let zone = topology
        .get("zone")
        .and_then(toml::Value::as_str)
        .unwrap_or("d8.ie");
    let routes = topology
        .get("route")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default();

    let declared: BTreeSet<String> = routes
        .iter()
        .filter(|route| route.get("script").and_then(toml::Value::as_str) == Some("decay-router"))
        .filter_map(|route| route.get("pattern").and_then(toml::Value::as_str))
        // `www.d8.ie/*` is the host redirect, not a prefix: it is part of the router's job but not
        // part of the origin's dynamic set.
        .filter(|pattern| !pattern.starts_with("www."))
        .map(str::to_owned)
        .collect();

    let expected: BTreeSet<String> = DYNAMIC_PREFIXES
        .iter()
        .map(|prefix| {
            let trimmed = prefix.trim_end_matches('/');
            if trimmed.is_empty() {
                format!("{zone}/")
            } else {
                format!("{zone}{trimmed}*")
            }
        })
        .collect();

    let missing: Vec<&String> = expected.difference(&declared).collect();
    let extra: Vec<&String> = declared.difference(&expected).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "topology routes drifted from DYNAMIC_PREFIXES\n  missing from topology: {missing:?}\n  not a dynamic prefix: {extra:?}"
    );
}

#[test]
fn every_web_record_is_inside_the_prune_bound() {
    let topology = topology();
    assert!(
        topology.is_ok(),
        "topology.toml: {:?}",
        topology.as_ref().err()
    );
    let Ok(topology) = topology else { return };
    let owned: BTreeSet<String> = topology
        .get("prune")
        .and_then(|prune| prune.get("dns_names"))
        .and_then(toml::Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let records = topology
        .get("dns")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default();
    for record in records {
        let name = record
            .get("name")
            .and_then(toml::Value::as_str)
            .unwrap_or_default();
        assert!(
            owned.contains(name),
            "{name} is in the topology but outside prune.dns_names, so it could never be removed"
        );
    }
}
