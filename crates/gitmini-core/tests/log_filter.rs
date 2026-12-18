//! Graph filter (`log_page { filter }`): which rows of a page satisfy the criteria. The page itself never changes; the
//! rows that match are reported in `LogPage.matched`. Text criteria are checked against the real `git log`.

mod common;
mod graphgen;

use gitmini_core::read::log::{self, LogPageArgs};
use gitmini_core::types::{LogFilter, LogPage, MergeFilter};
use graphgen::*;

/// main: first (v1) ── main work ──────── join side (merge)
///                 └── side work (author Zoë, committer Carol) ┘
fn scenario() -> TestRepo {
    let r = TestRepo::init();
    r.git_at(
        1_700_000_100,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first\n\nThe body mentions needles.",
        ],
    );
    r.git(&["tag", "v1"]);
    r.git(&["checkout", "-q", "-b", "side"]);
    commit_as(
        &r,
        1_700_000_300,
        ("Zoë Star", "zoe@example.com"),
        ("Carol", "carol@example.com"),
        "side work",
    );
    r.git(&["checkout", "-q", "main"]);
    r.git_at(
        1_700_000_200,
        &["commit", "-q", "--allow-empty", "-m", "main work"],
    );
    r.git_at(
        1_700_000_400,
        &["merge", "-q", "--no-ff", "side", "-m", "join side"],
    );
    r
}

/// An empty commit whose author and committer differ (the harness pins both through the environment, so the
/// identities are set here the same way).
fn commit_as(r: &TestRepo, time: i64, author: (&str, &str), committer: (&str, &str), msg: &str) {
    let date = format!("@{time} +0000");
    let out = std::process::Command::new(git_program())
        .current_dir(&r.path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", r.path.join(".gitmini-test-home"))
        .env("GIT_AUTHOR_NAME", author.0)
        .env("GIT_AUTHOR_EMAIL", author.1)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_NAME", committer.0)
        .env("GIT_COMMITTER_EMAIL", committer.1)
        .env("GIT_COMMITTER_DATE", &date)
        .args(["commit", "-q", "--allow-empty", "-m", msg])
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn page_with(o: &Opened, filter: Option<LogFilter>) -> LogPage {
    let args = LogPageArgs {
        filter,
        ..page_args(&o.repo)
    };
    log::log_page_blocking(&o.repo, &args).expect("log_page")
}

/// Subjects of the rows the filter reports, sorted; the report is `Some` (the filter had a criterion).
fn matching(o: &Opened, filter: LogFilter) -> Vec<String> {
    let page = page_with(o, Some(filter));
    let hits = page
        .matched
        .as_ref()
        .expect("a filter with a criterion reports its matches");
    let mut out: Vec<String> = page
        .rows
        .iter()
        .enumerate()
        .filter(|(i, _)| hits.contains(&(page.start + *i as u32)))
        .map(|(_, r)| r.summary.clone())
        .collect();
    out.sort();
    out
}

/// Subjects `git log --all` finds with these extra arguments, sorted.
fn git_subjects(r: &TestRepo, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["log", "--all", "--format=%s"];
    args.extend_from_slice(extra);
    let mut out = git_lines(&r.path, &args);
    out.sort();
    out
}

fn filter() -> LogFilter {
    LogFilter::default()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn no_criterion_means_no_report_and_the_rows_do_not_change() {
    let r = scenario();
    let o = open_complete(&r.path);
    let plain = page_with(&o, None);
    assert!(plain.matched.is_none());
    for blank in [
        filter(),
        LogFilter {
            author: Some("   ".into()),
            message: Some(String::new()),
            ..filter()
        },
    ] {
        assert!(
            page_with(&o, Some(blank)).matched.is_none(),
            "blank text is no criterion"
        );
    }
    let filtered = page_with(
        &o,
        Some(LogFilter {
            author: Some("zoe".into()),
            ..filter()
        }),
    );
    let oids = |p: &LogPage| p.rows.iter().map(|r| r.oid.clone()).collect::<Vec<_>>();
    assert_eq!(
        oids(&plain),
        oids(&filtered),
        "a filter reports, it does not remove"
    );
}

#[test]
fn author_is_name_or_email_without_regard_to_case_and_accents_of_the_query() {
    let r = scenario();
    let o = open_complete(&r.path);
    let by = |text: &str| {
        matching(
            &o,
            LogFilter {
                author: Some(text.into()),
                ..filter()
            },
        )
    };
    assert_eq!(by("zoe"), strings(&["side work"]), "the e-mail");
    assert_eq!(
        by("ZOË"),
        strings(&["side work"]),
        "the name, upper case, with an accent"
    );
    assert_eq!(by("star"), strings(&["side work"]));
    assert_eq!(by("bot"), strings(&["first", "join side", "main work"]));
    assert_eq!(
        by("carol"),
        Vec::<String>::new(),
        "Carol only committed `side work`"
    );
    assert_eq!(by("zoe"), git_subjects(&r, &["-i", "--author=zoe"]));
    assert_eq!(by("bot"), git_subjects(&r, &["-i", "--author=bot"]));
}

#[test]
fn committer_is_not_author() {
    let r = scenario();
    let o = open_complete(&r.path);
    let by = |text: &str| {
        matching(
            &o,
            LogFilter {
                committer: Some(text.into()),
                ..filter()
            },
        )
    };
    assert_eq!(by("carol"), strings(&["side work"]));
    assert_eq!(by("carol"), git_subjects(&r, &["-i", "--committer=carol"]));
    assert_eq!(by("zoe"), Vec::<String>::new());
}

#[test]
fn message_looks_in_the_body_too() {
    let r = scenario();
    let o = open_complete(&r.path);
    let by = |text: &str| {
        matching(
            &o,
            LogFilter {
                message: Some(text.into()),
                ..filter()
            },
        )
    };
    assert_eq!(by("needles"), strings(&["first"]), "only the body says it");
    assert_eq!(by("WORK"), strings(&["main work", "side work"]));
    assert_eq!(by("needles"), git_subjects(&r, &["-i", "--grep=needles"]));
    assert_eq!(by("work"), git_subjects(&r, &["-i", "--grep=work"]));
}

#[test]
fn sha_is_a_prefix_and_text_that_is_not_hex_matches_nothing() {
    let r = scenario();
    let o = open_complete(&r.path);
    let page = page_with(&o, None);
    let tip = &page.rows[0];
    let by = |text: &str| {
        matching(
            &o,
            LogFilter {
                sha: Some(text.into()),
                ..filter()
            },
        )
    };
    assert_eq!(by(&tip.oid[..7]), vec![tip.summary.clone()]);
    assert_eq!(by(&tip.oid.to_uppercase()[..9]), vec![tip.summary.clone()]);
    assert_eq!(by("xyz"), Vec::<String>::new());
    let none = page_with(
        &o,
        Some(LogFilter {
            sha: Some("xyz".into()),
            ..filter()
        }),
    );
    assert_eq!(
        none.matched,
        Some(Vec::new()),
        "a criterion that nothing satisfies still reports"
    );
}

#[test]
fn reference_matches_the_labels_of_the_row() {
    let r = scenario();
    let o = open_complete(&r.path);
    let by = |text: &str| {
        matching(
            &o,
            LogFilter {
                reference: Some(text.into()),
                ..filter()
            },
        )
    };
    assert_eq!(by("v1"), strings(&["first"]), "a tag");
    assert_eq!(by("side"), strings(&["side work"]), "a branch");
    assert_eq!(
        by("MAIN"),
        strings(&["join side"]),
        "the tip of main, whatever the case"
    );
    assert_eq!(by("nothing-like-this"), Vec::<String>::new());
}

#[test]
fn merges_only_or_leave_them_out() {
    let r = scenario();
    let o = open_complete(&r.path);
    let by = |m| {
        matching(
            &o,
            LogFilter {
                merges: Some(m),
                ..filter()
            },
        )
    };
    assert_eq!(by(MergeFilter::Only), strings(&["join side"]));
    assert_eq!(by(MergeFilter::Only), git_subjects(&r, &["--merges"]));
    assert_eq!(
        by(MergeFilter::Exclude),
        strings(&["first", "main work", "side work"])
    );
    assert_eq!(by(MergeFilter::Exclude), git_subjects(&r, &["--no-merges"]));
}

#[test]
fn dates_are_author_dates_and_both_ends_are_inclusive() {
    let r = scenario();
    let o = open_complete(&r.path);
    let between = |since, until| {
        matching(
            &o,
            LogFilter {
                since,
                until,
                ..filter()
            },
        )
    };
    assert_eq!(
        between(Some(1_700_000_200), None),
        strings(&["join side", "main work", "side work"])
    );
    assert_eq!(
        between(None, Some(1_700_000_200)),
        strings(&["first", "main work"])
    );
    assert_eq!(
        between(Some(1_700_000_200), Some(1_700_000_300)),
        strings(&["main work", "side work"])
    );
    assert_eq!(
        between(Some(1_700_000_201), Some(1_700_000_299)),
        Vec::<String>::new()
    );
    assert_eq!(
        between(Some(1_700_000_150), Some(1_700_000_350)),
        git_subjects(&r, &["--since=@1700000150", "--until=@1700000350"])
    );
}

#[test]
fn criteria_are_combined_with_and() {
    let r = scenario();
    let o = open_complete(&r.path);
    let f = LogFilter {
        author: Some("bot".into()),
        merges: Some(MergeFilter::Exclude),
        since: Some(1_700_000_150),
        ..filter()
    };
    assert_eq!(matching(&o, f), strings(&["main work"]));
}

#[test]
fn matches_are_ranks_of_the_whole_graph_not_of_the_page() {
    let r = scenario();
    let o = open_complete(&r.path);
    let all = page_with(&o, None);
    let want = all
        .rows
        .iter()
        .position(|r| r.summary == "first")
        .expect("first") as u32;
    let args = LogPageArgs {
        start_row: Some(want),
        filter: Some(LogFilter {
            message: Some("first".into()),
            ..filter()
        }),
        ..page_args(&o.repo)
    };
    let page = log::log_page_blocking(&o.repo, &args).expect("log_page");
    assert_eq!(page.start, want);
    assert_eq!(page.matched, Some(vec![want]));
}
