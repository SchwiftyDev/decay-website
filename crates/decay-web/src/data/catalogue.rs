//! The experience catalogue: the contract's directory file, read as strictly as the engine writes it (P3, D6).
//!
//! The engine is the writer (`src/cloud/experience_directory.cpp`); this is the site's reader. The two refuse the
//! same things for the same reasons, because a catalogue that is valid to one and not the other is two formats:
//!
//! * a malformed line rejects the whole file, so a game never disappears silently;
//! * a field this reader does not know is refused, so a newer file is refused by version rather than half-read;
//! * a name is one entry, and entries are sorted, so two writers converge on the same bytes and a static host's
//!   `ETag` means something.
//!
//! The file's header says `2`; D6's contract version is v3. They are different numbers on purpose: the header is
//! the listing's format, and a contract bump does not have to move it.
//!
//! @requirements F-02, F-09

use std::fmt;

/// The first word of the header line, so a file of some other kind is refused by name.
pub const HEADER_WORD: &str = "decay-experience-directory";
/// The header version this reader accepts. A newer one is refused by its number.
pub const HEADER_VERSION: u32 = 2;
/// Longest name, matching the engine's own limit.
pub const NAME_LIMIT: usize = 64;
/// A content or owner hash is 32 bytes of lowercase hex.
pub const HASH_HEX: usize = 64;
/// The fastest tick rate a listing may name (the plan's own ceiling).
pub const TICK_LIMIT: u32 = 240;

/// What the platform says about a listing: D20's three states, never a fourth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moderation {
    /// Listed and offered.
    Visible,
    /// Listed but not offered: a takedown in progress.
    Hidden,
    /// Not offered and not resolvable; its page is not rendered at all.
    Removed,
}

impl Moderation {
    /// The token the file uses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Removed => "removed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "visible" => Some(Self::Visible),
            "hidden" => Some(Self::Hidden),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }
}

/// One listed experience.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The URL key and the page's name.
    pub name: String,
    /// The document's hash: what a shard is addressed by.
    pub document: String,
    /// The manifest's hash: the root the chunks hang off.
    pub manifest: String,
    /// The publisher's spelling of the host, recorded rather than validated against a host set here.
    pub host: String,
    /// Tick rate the document declares.
    pub tick_hz: u32,
    /// Last content change, for display only.
    pub updated_ms: u64,
    /// Public owner id, never an account id (D13).
    pub owner: String,
    /// Moderation state.
    pub moderation: Moderation,
    /// First publish. An unchanged republish does not move it (D6).
    pub published_ms: u64,
}

/// Why a catalogue file was refused, and where.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    /// The first line is not this file's header.
    BadHeader,
    /// A header from a newer writer; refused by version.
    NewerVersion(u32),
    /// A line with too few fields, or a record missing a field.
    ShortLine,
    /// A field key this reader does not know.
    UnknownField,
    /// A key twice in one line, or one name twice in the file.
    DuplicateField,
    /// Empty, too long, or a character outside the closed set.
    BadName,
    /// Not 64 lowercase hex characters.
    BadHash,
    /// Zero, or above a rate no shard runs.
    BadTick,
    /// Empty, or outside the token set.
    BadHost,
    /// Not 64 lowercase hex characters.
    BadOwner,
    /// Not one of the three states.
    BadModeration,
    /// Zero, which is a publish that never happened.
    BadPublished,
    /// A non-numeric value where a number belongs.
    BadNumber,
}

impl Problem {
    fn sentence(self) -> String {
        match self {
            Self::BadHeader => {
                format!("the first line is not `# {HEADER_WORD} {HEADER_VERSION}`")
            }
            Self::NewerVersion(version) => format!(
                "this file says `{HEADER_WORD} {version}`; this reader knows version {HEADER_VERSION} and \
                 refuses a newer catalogue instead of reading half of it"
            ),
            Self::ShortLine => "a record is missing a field".to_owned(),
            Self::UnknownField => "a field this reader does not know".to_owned(),
            Self::DuplicateField => "a field appears twice".to_owned(),
            Self::BadName => format!(
                "a name must be 1 to {NAME_LIMIT} lower-case letters, digits, dots, dashes or underscores"
            ),
            Self::BadHash => format!("a hash must be {HASH_HEX} lower-case hex characters"),
            Self::BadTick => format!("a tick rate must be 1 to {TICK_LIMIT}"),
            Self::BadHost => "a host must be a non-empty token".to_owned(),
            Self::BadOwner => format!("an owner must be {HASH_HEX} lower-case hex characters"),
            Self::BadModeration => "moderation must be visible, hidden or removed".to_owned(),
            Self::BadPublished => "the first publish time must not be zero".to_owned(),
            Self::BadNumber => "a field that must be a number is not one".to_owned(),
        }
    }
}

/// A refusal with the line it happened on. Line 1 is the header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatalogueError {
    /// 1-based line number.
    pub line: usize,
    /// What was wrong.
    pub problem: Problem,
}

impl fmt::Display for CatalogueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "catalogue line {}: {}",
            self.line,
            self.problem.sentence()
        )
    }
}

/// A parsed catalogue, sorted by name.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Catalogue {
    entries: Vec<Entry>,
}

impl Catalogue {
    /// Build from entries, refusing an invalid one or a duplicate name.
    pub fn new(mut entries: Vec<Entry>) -> Result<Self, CatalogueError> {
        for entry in &entries {
            if let Some(problem) = check_entry(entry) {
                return Err(CatalogueError { line: 0, problem });
            }
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        for pair in entries.windows(2) {
            if pair[0].name == pair[1].name {
                return Err(CatalogueError {
                    line: 0,
                    problem: Problem::DuplicateField,
                });
            }
        }
        Ok(Self { entries })
    }

    /// Every entry, sorted by name.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Entries a page may be rendered for: visible and hidden, never removed.
    pub fn offerable(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.moderation != Moderation::Removed)
    }

    /// The canonical text: header, then one line per entry, sorted, newline terminated.
    ///
    /// Byte-identical to the engine's writer, which is what lets a test parse what this file writes and compare.
    #[must_use]
    pub fn serialize(&self) -> String {
        let mut out = format!("# {HEADER_WORD} {HEADER_VERSION}\n");
        for entry in &self.entries {
            out.push_str(&entry.name);
            out.push_str("\tdocument=");
            out.push_str(&entry.document);
            out.push_str("\tmanifest=");
            out.push_str(&entry.manifest);
            out.push_str("\ttick=");
            out.push_str(&entry.tick_hz.to_string());
            out.push_str("\thost=");
            out.push_str(&entry.host);
            out.push_str("\tupdated=");
            out.push_str(&entry.updated_ms.to_string());
            out.push_str("\towner=");
            out.push_str(&entry.owner);
            out.push_str("\tmoderation=");
            out.push_str(entry.moderation.name());
            out.push_str("\tpublished=");
            out.push_str(&entry.published_ms.to_string());
            out.push('\n');
        }
        out
    }

    /// Parse a file, or refuse it whole.
    ///
    /// One function on purpose: the refusal order is the contract (header, then each record's fields, then the
    /// file's names), and splitting it into per-field helpers would hide that order behind four call sites. The
    /// length lint is waived for that reason, not to avoid restructuring.
    #[allow(clippy::too_many_lines)]
    pub fn parse(text: &str) -> Result<Self, CatalogueError> {
        let mut lines = Vec::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if !line.is_empty() {
                lines.push(line);
            }
        }

        let Some(header) = lines.first() else {
            return Err(CatalogueError {
                line: 1,
                problem: Problem::BadHeader,
            });
        };
        check_header(header)?;

        let mut entries = Vec::new();
        for (index, line) in lines.iter().enumerate().skip(1) {
            let line_number = index + 1;
            let mut fields = line.split('\t');
            let Some(name) = fields.next() else {
                return Err(CatalogueError {
                    line: line_number,
                    problem: Problem::ShortLine,
                });
            };
            let mut entry = Entry {
                name: name.to_owned(),
                document: String::new(),
                manifest: String::new(),
                host: String::new(),
                tick_hz: 0,
                updated_ms: 0,
                owner: String::new(),
                moderation: Moderation::Visible,
                published_ms: 0,
            };
            let mut seen = [false; 8];
            let mut count = 0;
            for field in fields {
                count += 1;
                let Some((key, value)) = field.split_once('=') else {
                    return Err(CatalogueError {
                        line: line_number,
                        problem: Problem::UnknownField,
                    });
                };
                let slot = match key {
                    "document" => 0,
                    "manifest" => 1,
                    "tick" => 2,
                    "host" => 3,
                    "updated" => 4,
                    "owner" => 5,
                    "moderation" => 6,
                    "published" => 7,
                    _ => {
                        return Err(CatalogueError {
                            line: line_number,
                            problem: Problem::UnknownField,
                        });
                    }
                };
                if seen[slot] {
                    return Err(CatalogueError {
                        line: line_number,
                        problem: Problem::DuplicateField,
                    });
                }
                seen[slot] = true;
                let problem = match key {
                    "document" => {
                        value.clone_into(&mut entry.document);
                        None
                    }
                    "manifest" => {
                        value.clone_into(&mut entry.manifest);
                        None
                    }
                    "tick" => match value.parse::<u32>() {
                        Ok(tick) => {
                            entry.tick_hz = tick;
                            None
                        }
                        Err(_) => Some(Problem::BadNumber),
                    },
                    "host" => {
                        value.clone_into(&mut entry.host);
                        None
                    }
                    "updated" => match value.parse::<u64>() {
                        Ok(updated) => {
                            entry.updated_ms = updated;
                            None
                        }
                        Err(_) => Some(Problem::BadNumber),
                    },
                    "owner" => {
                        value.clone_into(&mut entry.owner);
                        None
                    }
                    "moderation" => match Moderation::parse(value) {
                        Some(state) => {
                            entry.moderation = state;
                            None
                        }
                        None => Some(Problem::BadModeration),
                    },
                    "published" => match value.parse::<u64>() {
                        Ok(published) => {
                            entry.published_ms = published;
                            None
                        }
                        Err(_) => Some(Problem::BadNumber),
                    },
                    _ => Some(Problem::UnknownField),
                };
                if let Some(problem) = problem {
                    return Err(CatalogueError {
                        line: line_number,
                        problem,
                    });
                }
            }
            if count < seen.len() || seen.iter().any(|present| !present) {
                return Err(CatalogueError {
                    line: line_number,
                    problem: Problem::ShortLine,
                });
            }
            if let Some(problem) = check_entry(&entry) {
                return Err(CatalogueError {
                    line: line_number,
                    problem,
                });
            }
            entries.push(entry);
        }

        Self::new(entries).map_err(|error| CatalogueError {
            line: error.line.max(1),
            problem: error.problem,
        })
    }
}

fn check_header(line: &str) -> Result<(), CatalogueError> {
    let mut words = line.split_whitespace();
    if words.next() != Some("#") || words.next() != Some(HEADER_WORD) {
        return Err(CatalogueError {
            line: 1,
            problem: Problem::BadHeader,
        });
    }
    let Some(version) = words.next() else {
        return Err(CatalogueError {
            line: 1,
            problem: Problem::BadHeader,
        });
    };
    let Ok(version) = version.parse::<u32>() else {
        return Err(CatalogueError {
            line: 1,
            problem: Problem::BadHeader,
        });
    };
    if version > HEADER_VERSION {
        return Err(CatalogueError {
            line: 1,
            problem: Problem::NewerVersion(version),
        });
    }
    if version != HEADER_VERSION {
        return Err(CatalogueError {
            line: 1,
            problem: Problem::BadHeader,
        });
    }
    Ok(())
}

fn check_entry(entry: &Entry) -> Option<Problem> {
    if !is_name(&entry.name) {
        return Some(Problem::BadName);
    }
    if !is_hex(&entry.document) || !is_hex(&entry.manifest) {
        return Some(Problem::BadHash);
    }
    if entry.tick_hz == 0 || entry.tick_hz > TICK_LIMIT {
        return Some(Problem::BadTick);
    }
    if entry.host.is_empty() || !entry.host.chars().all(is_token_character) {
        return Some(Problem::BadHost);
    }
    if !is_hex(&entry.owner) {
        return Some(Problem::BadOwner);
    }
    if entry.published_ms == 0 {
        return Some(Problem::BadPublished);
    }
    None
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_LIMIT
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '.' | '-' | '_')
        })
}

fn is_token_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | ':' | '/' | '@')
}

fn is_hex(value: &str) -> bool {
    value.len() == HASH_HEX
        && value
            .chars()
            .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(digit: char) -> String {
        std::iter::repeat_n(digit, HASH_HEX).collect()
    }

    fn entry(name: &str) -> Entry {
        Entry {
            name: name.to_owned(),
            document: hash('a'),
            manifest: hash('b'),
            host: "dedicated".to_owned(),
            tick_hz: 60,
            updated_ms: 1_000,
            owner: hash('0'),
            moderation: Moderation::Visible,
            published_ms: 500,
        }
    }

    const FIXTURE: &str = "# decay-experience-directory 2\n\
moon\tdocument=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\
\tmanifest=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\
\ttick=60\thost=dedicated\tupdated=1000\
\towner=0000000000000000000000000000000000000000000000000000000000000000\
\tmoderation=visible\tpublished=500\n";

    #[test]
    fn f02_the_engine_fixture_parses_and_round_trips() {
        let catalogue = Catalogue::parse(FIXTURE).expect("fixture");
        assert_eq!(catalogue.entries().len(), 1);
        assert_eq!(catalogue.entries()[0].name, "moon");
        assert_eq!(catalogue.entries()[0].host, "dedicated");
        assert_eq!(catalogue.entries()[0].tick_hz, 60);
        assert_eq!(catalogue.serialize(), FIXTURE);
    }

    #[test]
    fn f02_an_unsorted_file_is_read_sorted_and_written_sorted() {
        let backwards =
            Catalogue::new(vec![entry("zulu"), entry("alpha"), entry("mike")]).expect("catalogue");
        assert_eq!(
            backwards
                .entries()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "mike", "zulu"]
        );
        let text = backwards.serialize();
        let reparsed = Catalogue::parse(&text).expect("reparse");
        assert_eq!(reparsed, backwards);
        // Writing again changes nothing, which is what makes two publishers converge.
        assert_eq!(reparsed.serialize(), text);
    }

    #[test]
    fn f02_a_newer_catalogue_is_refused_by_its_version() {
        let error = Catalogue::parse("# decay-experience-directory 3\n").expect_err("version 3");
        assert_eq!(error.problem, Problem::NewerVersion(3));
        assert!(error.to_string().contains("directory 3"), "{error}");
        assert_eq!(error.line, 1);
    }

    #[test]
    fn f02_a_foreign_file_is_refused_by_its_header() {
        for text in ["moon\tdocument=x\n", "# decay-session-directory 2\n", "\n"] {
            let error = Catalogue::parse(text).expect_err("header");
            assert_eq!(error.problem, Problem::BadHeader, "{text:?}");
        }
    }

    #[test]
    fn f02_a_removed_entry_is_offerable_nowhere() {
        let mut hidden = entry("hidden");
        hidden.moderation = Moderation::Hidden;
        let mut removed = entry("removed");
        removed.moderation = Moderation::Removed;
        let catalogue = Catalogue::new(vec![hidden, removed, entry("live")]).expect("catalogue");
        let names: Vec<_> = catalogue
            .offerable()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["hidden", "live"]);
    }

    #[test]
    fn f02_each_rule_the_engine_checks_is_checked_here_too() {
        let cases: Vec<(Entry, Problem)> = vec![
            (
                Entry {
                    name: "Moon".to_owned(),
                    ..entry("moon")
                },
                Problem::BadName,
            ),
            (
                Entry {
                    document: hash('A'),
                    ..entry("moon")
                },
                Problem::BadHash,
            ),
            (
                Entry {
                    tick_hz: 0,
                    ..entry("moon")
                },
                Problem::BadTick,
            ),
            (
                Entry {
                    tick_hz: 241,
                    ..entry("moon")
                },
                Problem::BadTick,
            ),
            (
                Entry {
                    host: String::new(),
                    ..entry("moon")
                },
                Problem::BadHost,
            ),
            (
                Entry {
                    owner: "nope".to_owned(),
                    ..entry("moon")
                },
                Problem::BadOwner,
            ),
            (
                Entry {
                    published_ms: 0,
                    ..entry("moon")
                },
                Problem::BadPublished,
            ),
        ];
        for (bad, problem) in cases {
            let error = Catalogue::new(vec![bad]).expect_err("refused");
            assert_eq!(error.problem, problem);
        }
    }

    #[test]
    fn f02_a_malformed_line_rejects_the_file_rather_than_one_game() {
        let mut text = FIXTURE.to_owned();
        text.push_str("moon\tdocument=");
        text.push_str(&hash('a'));
        text.push('\n');
        let error = Catalogue::parse(&text).expect_err("short line");
        assert_eq!(error.line, 3);
        assert_eq!(error.problem, Problem::ShortLine);

        let unknown = FIXTURE.replace("tick=60", "tick=60\tcolour=red");
        let error = Catalogue::parse(&unknown).expect_err("unknown field");
        assert_eq!(error.problem, Problem::UnknownField);

        let duplicated = FIXTURE.replace("tick=60", "tick=60\ttick=60");
        let error = Catalogue::parse(&duplicated).expect_err("duplicate field");
        assert_eq!(error.problem, Problem::DuplicateField);

        let repeated = format!("{FIXTURE}{}", FIXTURE.lines().nth(1).expect("entry line"));
        let error = Catalogue::parse(&repeated).expect_err("duplicate name");
        assert_eq!(error.problem, Problem::DuplicateField);
    }

    #[test]
    fn f02_crlf_and_a_missing_final_newline_are_tolerated() {
        let crlf = FIXTURE.replace('\n', "\r\n");
        let parsed = Catalogue::parse(&crlf).expect("crlf");
        assert_eq!(parsed.entries().len(), 1);
        let without_final = FIXTURE.trim_end_matches('\n');
        let parsed = Catalogue::parse(without_final).expect("no final newline");
        assert_eq!(parsed.entries().len(), 1);
    }
}
