use super::*;

fn out(stderr: &str) -> GitOutput {
    GitOutput {
        code: 1,
        stdout: vec![],
        stderr: stderr.into(),
    }
}
fn map(stderr: &str) -> AppError {
    map_failure(&["x".to_string()], &out(stderr), &RunOpts::default())
}
fn map_cmd(cmd: &'static str, stderr: &str) -> AppError {
    map_failure(
        &["x".to_string()],
        &out(stderr),
        &RunOpts {
            command: Some(cmd),
            ..Default::default()
        },
    )
}

#[test]
fn untracked_overwritten() {
    let e = map(concat!(
        "error: The following untracked working tree files would be overwritten by checkout:\n",
        "\tnew.txt\n\tdir/b.txt\n",
        "Please move or remove them before you switch branches.\nAborting\n",
    ));
    assert_eq!(e.code, ErrorCode::UntrackedWouldBeOverwritten);
    assert_eq!(e.detail("paths").unwrap(), &json!(["new.txt", "dir/b.txt"]));
}

#[test]
fn dirty_worktree_checkout_and_merge() {
    let e = map(concat!(
        "error: Your local changes to the following files would be overwritten by checkout:\n",
        "\ta.txt\n",
        "Please commit your changes or stash them before you switch branches.\nAborting\n",
    ));
    assert_eq!(e.code, ErrorCode::DirtyWorktree);
    assert_eq!(e.detail("paths").unwrap(), &json!(["a.txt"]));
    let e = map(concat!(
        "error: Your local changes to the following files would be overwritten by merge:\n",
        "\tf.txt\n",
        "Please commit your changes or stash them before you merge.\nAborting\n",
    ));
    assert_eq!(e.code, ErrorCode::DirtyWorktree);
    let e = map("error: Entry 'src/x.rs' not uptodate. Cannot merge.\n");
    assert_eq!(e.code, ErrorCode::DirtyWorktree);
    assert_eq!(e.detail("paths").unwrap(), &json!(["src/x.rs"]));
    let e = map(
        "error: cannot rebase: You have unstaged changes.\nerror: Please commit or stash them.\n",
    );
    assert_eq!(e.code, ErrorCode::DirtyWorktree);
}

#[test]
fn dirty_paths_truncated_to_20() {
    let mut s = String::from(
        "error: Your local changes to the following files would be overwritten by checkout:\n",
    );
    for i in 0..30 {
        s.push_str(&format!("\tf{i}.txt\n"));
    }
    s.push_str("Please commit your changes or stash them before you switch branches.\n");
    let e = map(&s);
    assert_eq!(e.detail("paths").unwrap().as_array().unwrap().len(), 20);
}

#[test]
fn identity_missing() {
    assert_eq!(
        map("Author identity unknown\n\n*** Please tell me who you are.\n").code,
        ErrorCode::IdentityMissing
    );
    assert_eq!(
        map("fatal: empty ident name (for <>) not allowed\n").code,
        ErrorCode::IdentityMissing
    );
}

#[test]
fn auth_reasons() {
    let e = map(concat!(
        "remote: Permission to x denied.\n",
        "fatal: unable to access 'https://github.com/o/r.git/': The requested URL returned error: 403\n",
    ));
    assert_eq!(e.code, ErrorCode::AuthRequired);
    assert_eq!(e.detail("reason").unwrap(), "forbidden");
    assert_eq!(e.detail("host").unwrap(), "github.com");
    assert_eq!(
        map("Host key verification failed.\nfatal: Could not read from remote repository.\n")
            .detail("reason")
            .unwrap(),
        "host-key"
    );
    let reason = |stderr: &str| map(stderr).detail("reason").unwrap().clone();
    assert_eq!(
        reason(concat!(
            "git@github.com: Permission denied (publickey).\n",
            "fatal: Could not read from remote repository.\n",
        )),
        "publickey"
    );
    assert_eq!(
        reason(concat!(
            "fatal: could not read Username for 'https://github.com': ",
            "terminal prompts disabled\n",
        )),
        "credentials"
    );
    assert_eq!(
        reason(concat!(
            "remote: Invalid username or password.\n",
            "fatal: Authentication failed for 'https://github.com/o/r.git/'\n",
        )),
        "credentials"
    );
}

#[test]
fn rejected_variants() {
    let e = map(
        " ! [rejected]        main -> main (non-fast-forward)\nerror: failed to push some refs to '/tmp/o.git'\n",
    );
    assert_eq!(e.code, ErrorCode::RejectedNonFf);
    assert_eq!(e.detail("stale").unwrap(), false);
    assert_eq!(e.detail("operation").unwrap(), "push");
    let e = map(" ! [rejected]        main -> main (fetch first)\n");
    assert_eq!(e.detail("stale").unwrap(), false);
    let e = map(" ! [rejected]        topic -> topic (stale info)\n");
    assert_eq!(e.detail("stale").unwrap(), true);
    let e = map(" ! [rejected]        topic -> topic (remote ref updated since checkout)\n");
    assert_eq!(e.detail("stale").unwrap(), true);
    let e = map_failure(
        &["merge".into()],
        &out("fatal: Not possible to fast-forward, aborting.\n"),
        &RunOpts {
            rejected_operation: Some("merge"),
            ..Default::default()
        },
    );
    assert_eq!(e.code, ErrorCode::RejectedNonFf);
    assert_eq!(e.detail("operation").unwrap(), "merge");
}

#[test]
fn lock_file() {
    let e = map(concat!(
        "fatal: Unable to create '/r/.git/index.lock': File exists.\n\n",
        "Another git process seems to be running...\n",
    ));
    assert_eq!(e.code, ErrorCode::Busy);
    assert_eq!(e.detail("reason").unwrap(), "lock");
    assert_eq!(e.detail("lockFile").unwrap(), "/r/.git/index.lock");
    let e = map("error: Unable to create '/r/.git/refs/heads/x.lock': File exists.\n");
    assert_eq!(e.detail("lockFile").unwrap(), "/r/.git/refs/heads/x.lock");
}

#[test]
fn dubious_ownership_and_checked_out() {
    let e = map("fatal: detected dubious ownership in repository at '/x'\n");
    assert_eq!(e.code, ErrorCode::NotARepo);
    assert_eq!(e.detail("reason").unwrap(), "dubious-ownership");
    let e = map("fatal: 'feature' is already checked out at '/tmp/wt'\n");
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    assert_eq!(e.detail("reason").unwrap(), "checked-out-elsewhere");
    assert_eq!(e.detail("path").unwrap(), "/tmp/wt");
    let e = map("fatal: 'feature' is already used by worktree at '/tmp/wt2'\n");
    assert_eq!(e.detail("path").unwrap(), "/tmp/wt2");
    let e = map("error: cannot delete branch 'feature' used by worktree at '/tmp/wt3'\n");
    assert_eq!(e.detail("reason").unwrap(), "checked-out-elsewhere");
    assert_eq!(e.detail("path").unwrap(), "/tmp/wt3");
}

#[test]
fn network_errors() {
    assert_eq!(
        map("fatal: unable to access 'https://x.test/r.git/': Could not resolve host: x.test\n")
            .code,
        ErrorCode::Network
    );
    assert_eq!(
        map(concat!(
            "fatal: unable to access 'https://x.test/r.git/': Operation too slow. ",
            "Less than 1000 bytes/sec transferred the last 30 seconds\n",
        ))
        .code,
        ErrorCode::Network
    );
    assert_eq!(
        map(concat!(
            "fatal: Could not read from remote repository.\n\n",
            "Please make sure you have the correct access rights\n",
        ))
        .code,
        ErrorCode::Network
    );
}

#[test]
fn fallthrough_is_git_failed_with_remote_reason() {
    let e = map(concat!(
        "remote: error: GH006: Protected branch update failed\n",
        " ! [remote rejected] main -> main (protected branch hook declined)\n",
    ));
    assert_eq!(e.code, ErrorCode::GitFailed);
    assert_eq!(
        e.detail("reason").unwrap(),
        "protected branch hook declined"
    );
    assert_eq!(e.detail("exitCode").unwrap(), 1);
    let e = map("hook said no\n");
    assert_eq!(e.code, ErrorCode::GitFailed);
    assert_eq!(e.message, "hook said no");
}

#[test]
fn command_specific_patterns() {
    assert_eq!(
        map_cmd(
            "stash_apply",
            "error: Conflicts in index. Try without --index.\n"
        )
        .code,
        ErrorCode::IndexConflict
    );
    assert_eq!(
        map_cmd(
            "stage_hunk",
            "error: patch failed: a.txt:3\nerror: a.txt: patch does not apply\n"
        )
        .code,
        ErrorCode::Stale
    );
    // without the relevant command, the pattern falls to GIT_FAILED
    assert_eq!(
        map_cmd("stage_paths", "error: patch does not apply\n").code,
        ErrorCode::GitFailed
    );
}

#[test]
fn precedence_untracked_before_dirty() {
    // "Would be overwriten by merge" with untracked files: pattern 1 first
    let e = map(concat!(
        "error: The following untracked working tree files would be overwritten by merge:\n",
        "\tx\n",
        "Please move or remove them before you merge.\n",
    ));
    assert_eq!(e.code, ErrorCode::UntrackedWouldBeOverwritten);
}
