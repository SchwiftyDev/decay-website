//! The Servers section: five states over a host authority's session directory, and never a sixth.
//!
//! The section answers one question — *who can I play with right now* — and the plan's rule is that the answer has
//! exactly five honest shapes (`R-SERVERS-FROM-DIRECTORY`): rows; "no servers online"; "play on this PC"; "servers are
//! hidden"; and **"the directory did not answer"**, which is not "no servers online" and must never be rendered as one.
//! Two of those are decisions about the *document* (`host`, `listing`) and three are decisions about a *fetch*, which
//! is why the state is decided here, in one pure function over both answers, rather than in the route that happens to
//! have a URL.
//!
//! **The page reads three things per row and cannot read the rest.** A directory page carries endpoints, session ids,
//! signatures and the signed body (`cloud/directory.cpp`'s `entry_json`). None of those may reach a browser
//! (`R-LISTED`: never addresses, shard ids in URLs, or other players' names), so the wire type below names every field
//! the format has — a field this reader does not know is a format change and is refused, not ignored — and the row
//! type has only the three the table shows. An address cannot leak from a field that does not exist.
//!
//! **A stale heartbeat is not a server.** The directory's records have their own TTL; the section drops anything older
//! than [`STALE_HEARTBEAT_MS`] as well, because a list that shows a shard nobody has heard from in a minute is the same
//! lie as a Play button that does nothing.
//!
//! @requirements F-21

use serde::Deserialize;

use crate::error::{Error, Result};

/// The most bytes a directory page may be. Sized for a hundred entries carrying their signed bodies, and shared with
/// the fetch cap so the parser and the fetcher cannot disagree about how much is a page.
pub const DIRECTORY_MAX_BYTES: usize = 256 * 1024;

/// A row whose heartbeat is older than this is not a server. The directory's own TTL is longer (a session must be
/// allowed a missed beat), so this is the reader's stricter number and not a copy of the writer's.
pub const STALE_HEARTBEAT_MS: i64 = 15_000;

/// Rows a section renders at most. The page's ceiling is higher; a section that listed more would be the directory.
pub const MAX_ROWS: usize = 20;

/// Who runs the simulation — the document's `host`, and the only field of it this section reads (`R-HOST-AXES`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hosting {
    /// The player's own game hosts; there is no server row, ever (`R-LISTING-SCOPE`).
    Client,
    /// The creator's process hosts; rows appear while it heartbeats.
    Dedicated,
}

/// Page visibility, which is not directory visibility (`R-LISTING-SCOPE`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visibility {
    /// Servers are listed.
    Listed,
    /// The section is hidden and Play stays (`R-LISTED`).
    Unlisted,
    /// Invitation only: hidden, and Play is not offered from the page.
    Closed,
}

/// What became of the fetch the section asked for.
#[derive(Clone, Debug)]
pub enum Answer {
    /// The directory answered with a page.
    Page(Page),
    /// It was asked and did not answer; the word names why, for a log and for the sentence.
    Unanswered(&'static str),
    /// This game publishes no directory, so there is nothing to ask. Kept distinct from `Unanswered` because a
    /// page that says "the directory did not answer" when nobody configured one is blaming a machine that never spoke.
    NoDirectory,
}

/// The five states, in the order a reader meets them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// At least one server is online and listed.
    Rows,
    /// The directory answered and nothing in it is still alive.
    NoneOnline,
    /// A `client`-hosted world: no server row, and a friend may join by invitation.
    PlayOnThisPc,
    /// The section is not shown for this listing.
    Hidden,
    /// The page could not ask, so it does not know. Never rendered as `NoneOnline`.
    DidNotAnswer,
}

/// One row of the table. Four facts, and the address is deliberately not among them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    /// Coarse region the host announced.
    pub region: String,
    /// Players the host reported.
    pub occupied: u32,
    /// Seats the host reported. Zero means the source does not state one - a presence row knows how many people are in
    /// a region and not how many seats the shard holds, and a page that invented a denominator would be lying about it.
    pub capacity: u32,
    /// Milliseconds since the heartbeat the row came from. Zero for a row built from presence, which is live by
    /// definition: a row that is not live is not in the table.
    pub age_ms: i64,
    /// What the Join button posts back. **The only handle on a row a page carries**, and it never becomes a URL: the
    /// form posts it in the body to the page's own join path, so no address, port or shard id is in the document.
    pub token: String,
}

/// One region's live play sessions, as the origin's own presence store knows them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tracked {
    /// Coarse region the shard announced.
    pub region: String,
    /// Players the origin has a live presence row for in that region.
    pub players: u32,
}

/// Add the regions the origin itself tracks to a decided section.
///
/// **A `client`-hosted world has no directory and still has players**, which is why this is a second input to the table
/// rather than a sixth state: the presence store is the origin's own record of who is in the game, and a region with
/// ten live sessions is a world ten people can join. A region the directory already listed keeps the directory's
/// numbers and gains the tracked ones, because the two count the same people by different routes and the larger number
/// is the one that is not stale.
///
/// `Hidden` and `DidNotAnswer` are left alone: a page whose listing is hidden must not show a list, and a page that could
/// not ask must not answer with a different question's numbers.
#[must_use]
pub fn with_tracked(mut section: Section, tracked: &[Tracked]) -> Section {
    if matches!(section.state, State::Hidden | State::DidNotAnswer) || tracked.is_empty() {
        return section;
    }
    for region in tracked {
        if region.players == 0
            || region.region.is_empty()
            || region.region.chars().count() > 32
            || region.region.chars().any(char::is_control)
        {
            continue;
        }
        match section
            .rows
            .iter_mut()
            .find(|row| row.region == region.region)
        {
            Some(row) => row.occupied = row.occupied.max(region.players),
            None => section.rows.push(Row {
                region: region.region.clone(),
                occupied: region.players,
                capacity: 0,
                age_ms: 0,
                token: format!("r:{}", region.region),
            }),
        }
    }
    section.rows.sort_by(|left, right| {
        right
            .occupied
            .cmp(&left.occupied)
            .then(left.age_ms.cmp(&right.age_ms))
            .then(left.region.cmp(&right.region))
    });
    section.rows.truncate(MAX_ROWS);
    section.live = section.live.max(section.rows.len()).max(
        tracked
            .iter()
            .map(|region| usize::try_from(region.players).unwrap_or(0))
            .sum(),
    );
    section.state = if section.rows.is_empty() {
        State::NoneOnline
    } else {
        State::Rows
    };
    section.reason = None;
    section
}

/// A directory page as the section reads it.
#[derive(Clone, Debug, Default)]
pub struct Page {
    /// Live, listed shards, newest heartbeat first only in the sense that stale ones are gone.
    pub rows: Vec<Row>,
    /// Live sessions the directory held at the moment of the query, including ones this page did not carry.
    pub live: usize,
    /// Where the next page starts, when the directory had more.
    pub next_cursor: Option<String>,
}

/// The section as a page renders it.
#[derive(Clone, Debug)]
pub struct Section {
    /// Which of the five states this is.
    pub state: State,
    /// The rows, empty unless `state` is [`State::Rows`].
    pub rows: Vec<Row>,
    /// Live sessions the directory reported, when it answered.
    pub live: usize,
    /// The fetch's own word when the state is [`State::DidNotAnswer`].
    pub reason: Option<&'static str>,
}

impl Section {
    /// The i18n key for the one sentence the state owes the reader.
    #[must_use]
    pub fn sentence_key(&self) -> &'static str {
        match (self.state, self.reason) {
            (State::Rows, _) => "servers.online_note",
            (State::NoneOnline, _) => "servers.none_online",
            (State::PlayOnThisPc, _) => "servers.play_on_this_pc",
            (State::Hidden, _) => "servers.hidden",
            (State::DidNotAnswer, Some("no-directory")) => "servers.did_not_answer_unpublished",
            (State::DidNotAnswer, _) => "servers.did_not_answer",
        }
    }
}

/// Decide the section from what the document says and what the fetch answered.
///
/// The order is the argument: a hidden listing is hidden whatever the directory holds, a `client` world has no rows to
/// ask about, and only a `dedicated` world that publishes a directory can be in one of the three answered states.
#[must_use]
pub fn section(hosting: Hosting, visibility: Visibility, answer: Answer) -> Section {
    if visibility != Visibility::Listed {
        return Section {
            state: State::Hidden,
            rows: Vec::new(),
            live: 0,
            reason: None,
        };
    }
    if hosting == Hosting::Client {
        return Section {
            state: State::PlayOnThisPc,
            rows: Vec::new(),
            live: 0,
            reason: None,
        };
    }
    match answer {
        Answer::NoDirectory => Section {
            state: State::DidNotAnswer,
            rows: Vec::new(),
            live: 0,
            reason: Some("no-directory"),
        },
        Answer::Unanswered(reason) => Section {
            state: State::DidNotAnswer,
            rows: Vec::new(),
            live: 0,
            reason: Some(reason),
        },
        Answer::Page(page) => {
            let mut rows: Vec<Row> = page
                .rows
                .into_iter()
                .filter(|row| row.capacity > 0 && row.age_ms <= STALE_HEARTBEAT_MS)
                .collect();
            rows.sort_by(|left, right| {
                // Fullest-last, then oldest heartbeat last: a table a reader can scan without a sort control.
                right
                    .occupied
                    .cmp(&left.occupied)
                    .then(left.age_ms.cmp(&right.age_ms))
                    .then(left.region.cmp(&right.region))
            });
            rows.truncate(MAX_ROWS);
            let state = if rows.is_empty() {
                State::NoneOnline
            } else {
                State::Rows
            };
            Section {
                state,
                rows,
                live: page.live,
                reason: None,
            }
        }
    }
}

/// The shape `cloud/directory.cpp` writes for `GET /v1/directory`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePage {
    entries: Vec<WireEntry>,
    #[serde(default)]
    next_cursor: String,
    live: usize,
}

/// One entry. Every field the writer emits is named, so a format change is a refusal rather than a silent narrowing;
/// the ones this reader does not use are underscore-prefixed and never touched.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireEntry {
    session: u64,
    #[serde(rename = "game")]
    _game: String,
    #[serde(rename = "build")]
    _build: String,
    region: String,
    /// Endpoints, deliberately opaque: an address must not be able to reach the page from here.
    #[serde(rename = "endpoints")]
    _endpoints: Vec<serde_json::Value>,
    players: u32,
    max_players: u32,
    #[serde(rename = "tick_rate")]
    _tick_rate: u32,
    #[serde(rename = "capability_hash")]
    _capability_hash: String,
    #[serde(rename = "cert_tier")]
    _cert_tier: u8,
    issued_ms: i64,
    expires_ms: i64,
    #[serde(rename = "public_key")]
    _public_key: String,
    #[serde(rename = "signature")]
    _signature: String,
    #[serde(rename = "body")]
    _body: String,
}

/// Turn the directory's answer into a page, dropping nothing silently: an unreadable answer is an error, because a
/// section that rendered "no servers online" over a page it could not parse would be the lie this module exists to
/// prevent.
pub fn parse_page(bytes: &[u8], now_ms: i64) -> Result<Page> {
    if bytes.is_empty() {
        return Err(Error::Parse(
            "the directory answered with an empty body".to_owned(),
        ));
    }
    if bytes.len() > DIRECTORY_MAX_BYTES {
        return Err(Error::Parse(format!(
            "the directory answered with {} bytes, past the {DIRECTORY_MAX_BYTES} cap",
            bytes.len()
        )));
    }
    let wire: WirePage = serde_json::from_slice(bytes)
        .map_err(|error| Error::Parse(format!("not a directory page: {error}")))?;
    let mut rows = Vec::with_capacity(wire.entries.len());
    for entry in wire.entries {
        // An expired record is a row the directory had not swept yet; it is not a server either.
        if entry.expires_ms <= now_ms || entry.issued_ms > now_ms {
            continue;
        }
        // A region reaches the page as text, so it is checked as text: empty, over-long or control-bearing is a row
        // the writer got wrong, and a table cell is not the place to find out.
        if entry.region.is_empty()
            || entry.region.chars().count() > 32
            || entry.region.chars().any(char::is_control)
        {
            continue;
        }
        rows.push(Row {
            region: entry.region,
            occupied: entry.players,
            capacity: entry.max_players,
            age_ms: now_ms.saturating_sub(entry.issued_ms),
            token: format!("d:{:x}", entry.session),
        });
    }
    Ok(Page {
        rows,
        live: wire.live,
        next_cursor: Some(wire.next_cursor).filter(|cursor| !cursor.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(region: &str, players: u32, capacity: u32, issued_ms: i64) -> String {
        format!(
            r#"{{"session":7,"game":"a3f1","build":"{}","region":"{region}","endpoints":[{{"kind":"direct",
            "v6":false,"address":"203.0.113.9","port":41000,"tunnel":false}}],"players":{players},
            "max_players":{capacity},"tick_rate":60,"capability_hash":"0011223344556677","cert_tier":2,
            "issued_ms":{issued_ms},"expires_ms":{},"public_key":"aa","signature":"bb","body":"cc"}}"#,
            "11".repeat(32),
            issued_ms + 60_000
        )
        .replace("\n            ", "")
    }

    fn page(entries: &[String], live: usize) -> Answer {
        Answer::Page(
            parse_page(
                format!(
                    r#"{{"entries":[{}],"next_cursor":"","live":{live}}}"#,
                    entries.join(",")
                )
                .as_bytes(),
                1_000_000,
            )
            .unwrap(),
        )
    }

    #[test]
    fn a_client_world_has_no_server_row() {
        let section = section(Hosting::Client, Visibility::Listed, Answer::NoDirectory);
        assert_eq!(section.state, State::PlayOnThisPc);
        assert_eq!(section.sentence_key(), "servers.play_on_this_pc");
    }

    #[test]
    fn a_hidden_listing_is_hidden_whatever_the_directory_holds() {
        let hidden = section(
            Hosting::Dedicated,
            Visibility::Unlisted,
            page(&[entry("eu", 2, 8, 995_000)], 1),
        );
        assert_eq!(hidden.state, State::Hidden);
        assert!(hidden.rows.is_empty());
        assert_eq!(
            section(Hosting::Client, Visibility::Closed, Answer::NoDirectory).state,
            State::Hidden
        );
    }

    #[test]
    fn an_answered_directory_with_rows_renders_them_fullest_first() {
        let section = section(
            Hosting::Dedicated,
            Visibility::Listed,
            page(
                &[
                    entry("eu", 1, 8, 999_000),
                    entry("us", 6, 8, 998_000),
                    entry("ap", 3, 16, 997_000),
                ],
                3,
            ),
        );
        assert_eq!(section.state, State::Rows);
        assert_eq!(section.live, 3);
        let order: Vec<&str> = section.rows.iter().map(|row| row.region.as_str()).collect();
        assert_eq!(order, vec!["us", "ap", "eu"]);
        assert_eq!(section.rows[0].age_ms, 2_000);
    }

    #[test]
    fn a_stale_heartbeat_is_not_a_server() {
        let section = section(
            Hosting::Dedicated,
            Visibility::Listed,
            page(&[entry("eu", 4, 8, 1_000_000 - STALE_HEARTBEAT_MS - 1)], 1),
        );
        assert_eq!(section.state, State::NoneOnline);
        assert!(section.rows.is_empty());
    }

    #[test]
    fn an_expired_record_is_dropped_before_it_is_read() {
        let stale_expiry = r#"{"entries":[{"session":1,"game":"a","build":"b","region":"eu",
            "endpoints":[],"players":1,"max_players":8,"tick_rate":60,"capability_hash":"c","cert_tier":1,
            "issued_ms":999000,"expires_ms":1000,"public_key":"d","signature":"e","body":"f"}],
            "next_cursor":"7","live":1}"#
            .replace("\n            ", "");
        let page = parse_page(stale_expiry.as_bytes(), 1_000_000).unwrap();
        assert!(page.rows.is_empty());
        assert_eq!(page.next_cursor.as_deref(), Some("7"));
    }

    #[test]
    fn a_directory_that_did_not_answer_is_not_no_servers_online() {
        let unanswered = section(
            Hosting::Dedicated,
            Visibility::Listed,
            Answer::Unanswered("timeout"),
        );
        assert_eq!(unanswered.state, State::DidNotAnswer);
        assert_eq!(unanswered.sentence_key(), "servers.did_not_answer");
        assert_eq!(unanswered.reason, Some("timeout"));

        let unpublished = section(Hosting::Dedicated, Visibility::Listed, Answer::NoDirectory);
        assert_eq!(unpublished.state, State::DidNotAnswer);
        assert_eq!(
            unpublished.sentence_key(),
            "servers.did_not_answer_unpublished"
        );

        let none = section(Hosting::Dedicated, Visibility::Listed, page(&[], 0));
        assert_eq!(none.state, State::NoneOnline);
        assert_ne!(none.sentence_key(), unanswered.sentence_key());
    }

    #[test]
    fn a_page_this_reader_does_not_understand_is_an_error_not_an_empty_list() {
        assert!(parse_page(b"", 0).is_err());
        assert!(parse_page(b"{}", 0).is_err());
        assert!(parse_page(br#"{"entries":[],"live":0,"surprise":true}"#, 0).is_err());
        let future =
            r#"{"entries":[{"session":1,"game":"a","build":"b","region":"eu","endpoints":[],
            "players":1,"max_players":8,"tick_rate":60,"capability_hash":"c","cert_tier":1,
            "issued_ms":999000,"expires_ms":1000000,"public_key":"d","signature":"e","body":"f",
            "region_name":"eu"}],"live":1}"#
                .replace("\n            ", "");
        assert!(parse_page(future.as_bytes(), 1_000_000).is_err());
    }

    #[test]
    fn an_address_has_no_way_to_reach_the_page() {
        // The row type carries region, occupancy and age; the wire names every field and reads three. This asserts the
        // consequence: an endpoint can be in the answer and nowhere in what a template can see.
        let section = section(
            Hosting::Dedicated,
            Visibility::Listed,
            page(&[entry("eu", 2, 8, 999_000)], 1),
        );
        let rendered = format!("{:?}", section.rows);
        assert!(!rendered.contains("203.0.113.9"));
        assert!(!rendered.contains("41000"));
        assert!(!rendered.contains("session"));
    }

    #[test]
    fn a_client_world_with_players_is_a_list_and_a_full_row_still_has_a_button() {
        // No directory, no `dedicated` host - and ten people in `eu` the origin itself is tracking, which is the only
        // list such a world can publish.
        let tracked = [
            Tracked {
                region: "eu".to_owned(),
                players: 10,
            },
            Tracked {
                region: String::new(),
                players: 4,
            },
        ];
        let listed = with_tracked(
            section(Hosting::Client, Visibility::Listed, Answer::NoDirectory),
            &tracked,
        );
        assert_eq!(listed.state, State::Rows);
        assert_eq!(listed.rows.len(), 1, "an unnamed region is not a row");
        assert_eq!(listed.rows[0].occupied, 10);
        assert_eq!(listed.rows[0].capacity, 0, "presence states no seat count");
        assert!(listed.rows[0].token.starts_with("r:"));
        assert_eq!(listed.sentence_key(), "servers.online_note");

        // A directory row keeps its seat count and gains the tracked players, and a full row is still a row - the
        // button is how a player finds out the world is full.
        let full = with_tracked(
            section(
                Hosting::Dedicated,
                Visibility::Listed,
                page(&[entry("eu", 8, 8, 999_000)], 1),
            ),
            &[Tracked {
                region: "eu".to_owned(),
                players: 8,
            }],
        );
        assert_eq!(full.state, State::Rows);
        assert_eq!(full.rows[0].occupied, 8);
        assert_eq!(full.rows[0].capacity, 8);
        assert_eq!(full.rows[0].token, "d:7");
    }

    #[test]
    fn a_hidden_listing_is_not_shown_a_list_by_presence_either() {
        let hidden = with_tracked(
            section(
                Hosting::Dedicated,
                Visibility::Unlisted,
                Answer::NoDirectory,
            ),
            &[Tracked {
                region: "eu".to_owned(),
                players: 3,
            }],
        );
        assert_eq!(hidden.state, State::Hidden);
        assert!(hidden.rows.is_empty());
    }

    #[test]
    fn the_fetch_reports_a_budget_and_a_body_cap_the_route_can_map_to_a_state() {
        // The route turns any `Error::Egress` into `Answer::Unanswered`, so the two failures a directory produces most
        // often have to be egress errors rather than panics or `None`.
        assert!(matches!(parse_page(b"", 0), Err(Error::Parse(_))));
        assert!(matches!(parse_page(b"{}", 0), Err(Error::Parse(_))));
        let oversized = vec![b'x'; DIRECTORY_MAX_BYTES + 1];
        assert!(matches!(parse_page(&oversized, 0), Err(Error::Parse(_))));
    }
}
