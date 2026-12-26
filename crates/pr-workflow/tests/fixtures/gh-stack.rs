use std::ffi::OsStr;
use std::io::Write;
use std::process::{Command, Output};

type Failure = Box<dyn std::error::Error>;

/// Records each gh-stack invocation with the repository it targets and whether it ran under the stack lease.
fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        println!(
            "gh stack version {}",
            std::env::var("GH_STACK_FIXTURE_VERSION").unwrap_or_else(|_| "0.3.0".into())
        );
        return Ok(());
    }
    let token = std::env::var("DOTGUARD_STACK").ok();
    let lease = std::env::var_os("GH_STACK_FIXTURE_LEASE")
        .and_then(|path| std::fs::read_to_string(path).ok());
    let leased = token.is_some() && token == lease;
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::var_os("GH_STACK_FIXTURE_LOG").ok_or("log missing")?)?;
    writeln!(
        log,
        "gh-stack {} repo={} leased={leased} notifier={}",
        args.join(" "),
        std::env::var("GH_REPO").unwrap_or_default(),
        std::env::var("GH_STACK_NO_UPDATE_NOTIFIER").unwrap_or_default()
    )?;
    if let Ok(code) = std::env::var("GH_STACK_FIXTURE_EXIT") {
        std::process::exit(code.parse()?);
    }
    match args.first().map(String::as_str) {
        Some("rebase") => {
            restack()?;
            if let Ok(branch) = std::env::var("GH_STACK_FIXTURE_SWITCH_AFTER_REBASE") {
                git(&["switch", "--quiet", &branch])?;
            }
            Ok(())
        }
        Some("sync") => sync(),
        Some("push") => push(),
        Some("view") => view(),
        _ => Ok(()),
    }
}

fn run<S: AsRef<OsStr>>(arguments: &[S]) -> Result<Output, Failure> {
    let git = std::env::var_os("PWF_FIXTURE_REAL_GIT").ok_or("real Git missing")?;
    Ok(Command::new(git).args(arguments).output()?)
}

fn git<S: AsRef<OsStr>>(arguments: &[S]) -> Result<String, Failure> {
    let output = run(arguments)?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

/// Moves each branch to its rebased commit, as `branch=commit` lines name them, and returns whether any moved.
fn restack() -> Result<bool, Failure> {
    let rewrites = std::env::var("GH_STACK_FIXTURE_REWRITE").unwrap_or_default();
    let mut rebased = false;
    for line in rewrites.lines() {
        let (branch, commit) = line.split_once('=').ok_or("malformed rewrite")?;
        let reference = format!("refs/heads/{branch}");
        if git(&["rev-parse", &reference])? != commit {
            git(&["update-ref", &reference, commit])?;
            rebased = true;
        }
    }
    if rebased {
        git(&["reset", "--quiet", "--hard", "HEAD"])?;
    }
    Ok(rebased)
}

/// The members from the bottom, as `branch` or `branch=state` lines name them.
fn members() -> Vec<(String, String)> {
    std::env::var("GH_STACK_FIXTURE_MEMBERS")
        .unwrap_or_else(|_| "parent\nprior-topic\ntopic".into())
        .lines()
        .map(|line| line.split_once('=').unwrap_or((line, "open")))
        .map(|(branch, state)| (branch.to_owned(), state.to_owned()))
        .collect()
}

/// The branches gh-stack pushes, which leave out merged and queued members.
fn active() -> Vec<String> {
    members()
        .into_iter()
        .filter_map(|(branch, state)| (state == "open").then_some(branch))
        .collect()
}

/// Like gh-stack v0.3.0, leases the push only in the run that rebased and reports a failed push as a warning.
fn sync() -> Result<(), Failure> {
    fetch()?;
    let rebased = restack()?;
    if let Err(error) = publish(rebased) {
        eprintln!("Push failed: {error}");
    }
    eprintln!("Stack synced");
    if let Ok(branch) = std::env::var("GH_STACK_FIXTURE_SWITCH_AFTER_SYNC") {
        git(&["switch", "--quiet", &branch])?;
    }
    Ok(())
}

/// Leases every push, and fails with gh-stack's silent error after a refused one.
fn push() -> Result<(), Failure> {
    if std::env::var_os("GH_STACK_FIXTURE_MOVE_PARENT").is_some() {
        let attempt = run(&["update-ref", "refs/heads/parent", "refs/heads/topic"])?;
        if !attempt.status.success() {
            eprintln!("Concurrent update refused");
        }
    }
    fetch()?;
    if let Err(error) = publish(true) {
        eprintln!("failed to push: {error}");
        std::process::exit(1);
    }
    Ok(())
}

/// Prints the members like `gh-stack view --json`, which marks a member whose parent holds commits that it lacks.
fn view() -> Result<(), Failure> {
    let current = git(&["symbolic-ref", "--short", "HEAD"])?;
    let selected = if current == "other" {
        vec![(current.clone(), "open".to_owned())]
    } else {
        members()
    };
    let mut parent = "main".to_owned();
    let mut branches = Vec::new();
    for (branch, state) in selected {
        let (merged, queued) = (state == "merged", state == "queued");
        let stacked = run(&["merge-base", "--is-ancestor", &parent, &branch])?;
        let stale = !merged && stacked.status.code() == Some(1);
        branches.push(format!(
            r#"{{"name":"{branch}","isMerged":{merged},"isQueued":{queued},"needsRebase":{stale}}}"#
        ));
        if !merged {
            parent = branch;
        }
    }
    println!(
        r#"{{"trunk":"main","currentBranch":"{current}","branches":[{}]}}"#,
        branches.join(",")
    );
    Ok(())
}

/// Updates the tracking reference of each active branch, and passes over a branch the remote lacks.
fn fetch() -> Result<(), Failure> {
    if std::env::var_os("GH_STACK_FIXTURE_SKIP_FETCH").is_some() {
        return Ok(());
    }
    let remote = git(&["remote", "get-url", "origin"])?;
    let remote = if std::path::Path::new(&remote).is_absolute() {
        remote.as_str()
    } else {
        "../origin.git"
    };
    for branch in active() {
        let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        run(&["fetch", "--quiet", remote, &refspec])?;
    }
    Ok(())
}

/// Pushes every active branch together, with an explicit lease on each tracking reference when `force` holds.
fn publish(force: bool) -> Result<(), Failure> {
    let active = active();
    let mut arguments = ["push", "origin", "--atomic"].map(str::to_owned).to_vec();
    for branch in active.iter().filter(|_| force) {
        let tracking = format!("refs/remotes/origin/{branch}");
        let known = git(&["rev-parse", "--verify", "--quiet", &tracking]).unwrap_or_default();
        arguments.push(format!("--force-with-lease=refs/heads/{branch}:{known}"));
    }
    for branch in &active {
        arguments.push(format!("refs/heads/{branch}:refs/heads/{branch}"));
    }
    git(&arguments).map(drop)
}
