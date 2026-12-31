//! Graph filter: for each row of a `log_page`, does it satisfy every criterion of a `LogFilter`?
//!
//! The filter never removes a row: the page is the same with or without it, and the page only adds the ranks of the
//! rows that match (`LogPage.matched`), so the front can dim the others. Criteria are combined with AND.

use gix::ObjectId;

use super::log::{Needle, ShaPrefix};
use crate::types::{LogFilter, MergeFilter, RefLabel};

/// The `sha` criterion: a prefix of hexadecimal digits, or text that no commit id can start with.
enum Sha {
    Prefix(ShaPrefix),
    Invalid,
}

/// A `LogFilter` ready to be applied: texts folded once, blank criteria dropped.
pub(super) struct RowFilter {
    author: Option<Needle>,
    committer: Option<Needle>,
    message: Option<Needle>,
    reference: Option<Needle>,
    sha: Option<Sha>,
    since: Option<i64>,
    until: Option<i64>,
    merges: Option<MergeFilter>,
}

/// What is known of a row when it is judged.
pub(super) struct RowFacts<'a> {
    pub oid: &'a ObjectId,
    /// Raw commit object; `None` when it cannot be read (a criterion that needs it then fails).
    pub commit: Option<&'a [u8]>,
    pub parents: usize,
    pub stash: bool,
    pub labels: &'a [RefLabel],
}

/// The parts of a commit the criteria look at.
#[derive(Default)]
struct Parsed<'a> {
    author: Option<(&'a [u8], &'a [u8], i64)>,
    committer: Option<(&'a [u8], &'a [u8])>,
    message: Option<&'a [u8]>,
}

fn text(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

impl RowFilter {
    /// `None` when the filter has no criterion: there is then nothing to report.
    pub(super) fn new(f: &LogFilter) -> Option<Self> {
        let r = Self {
            author: text(&f.author).map(Needle::new),
            committer: text(&f.committer).map(Needle::new),
            message: text(&f.message).map(Needle::new),
            reference: text(&f.reference).map(Needle::new),
            sha: text(&f.sha).map(|s| ShaPrefix::parse(s).map_or(Sha::Invalid, Sha::Prefix)),
            since: f.since,
            until: f.until,
            merges: f.merges,
        };
        let any = r.author.is_some()
            || r.committer.is_some()
            || r.message.is_some()
            || r.reference.is_some()
            || r.sha.is_some()
            || r.since.is_some()
            || r.until.is_some()
            || r.merges.is_some();
        any.then_some(r)
    }

    fn needs_commit(&self) -> bool {
        self.author.is_some()
            || self.committer.is_some()
            || self.message.is_some()
            || self.since.is_some()
            || self.until.is_some()
    }

    pub(super) fn matches(&self, row: &RowFacts<'_>, hash_kind: gix::hash::Kind) -> bool {
        if !self.matches_row(row) {
            return false;
        }
        if !self.needs_commit() {
            return true;
        }
        let Some(bytes) = row.commit else {
            return false;
        };
        self.matches_commit(&parse(bytes, hash_kind))
    }

    /// The criteria that the row alone decides: sha, merge status and ref names.
    fn matches_row(&self, row: &RowFacts<'_>) -> bool {
        match &self.sha {
            Some(Sha::Invalid) => return false,
            Some(Sha::Prefix(p)) if !p.matches(row.oid) => return false,
            _ => {}
        }
        if let Some(mode) = self.merges {
            let merge = !row.stash && row.parents > 1;
            if merge != (mode == MergeFilter::Only) {
                return false;
            }
        }
        if let Some(n) = &self.reference
            && !row.labels.iter().any(|l| n.found_in(l.name.as_bytes()))
        {
            return false;
        }
        true
    }

    /// The criteria that need the commit object: author, committer, message and dates.
    fn matches_commit(&self, parsed: &Parsed<'_>) -> bool {
        let author = parsed.author.map(|(name, email, _)| (name, email));
        person_matches(self.author.as_ref(), author)
            && person_matches(self.committer.as_ref(), parsed.committer)
            && self
                .message
                .as_ref()
                .is_none_or(|n| parsed.message.is_some_and(|m| n.found_in(m)))
            && self.date_in_range(parsed.author.map(|(_, _, time)| time))
    }

    /// `since` / `until` on the author date (`None`: the commit has no author). Without either, every row passes.
    fn date_in_range(&self, author_time: Option<i64>) -> bool {
        if self.since.is_none() && self.until.is_none() {
            return true;
        }
        let Some(time) = author_time else {
            return false;
        };
        !(self.since.is_some_and(|s| time < s) || self.until.is_some_and(|u| time > u))
    }
}

/// A criterion on a person: absent, it passes; otherwise the name or the email of the person must contain it.
fn person_matches(needle: Option<&Needle>, person: Option<(&[u8], &[u8])>) -> bool {
    needle.is_none_or(|n| person.is_some_and(|(name, email)| n.found_in(name) || n.found_in(email)))
}

fn parse(data: &[u8], hash_kind: gix::hash::Kind) -> Parsed<'_> {
    use gix::objs::commit::ref_iter::Token;
    let mut out = Parsed::default();
    for tok in gix::objs::CommitRefIter::from_bytes(data, hash_kind) {
        match tok {
            Ok(Token::Author { signature }) => {
                out.author = Some((signature.name, signature.email, signature.seconds()));
            }
            Ok(Token::Committer { signature }) => {
                out.committer = Some((signature.name, signature.email));
            }
            Ok(Token::Message(m)) => {
                out.message = Some(m);
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    out
}
