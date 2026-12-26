//! Whether the remote holds the heads of a restacked stack, and the retry of a push that failed.

use super::{Lease, Target, commit_of, git_output, require, require_checkout, stack_tool};
use anyhow::{Context, Result, ensure};
use platform::issue_context::{checkout, is_ancestor};
use platform::refusal::{Refusal, command};
use rules::restack_rules::{RemoteHead, drops_foreign_commits, unpublished};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Stdio};

const UNPUBLISHED: &str = "the remote lacks the local head of each listed stack branch; fix what refused the push, then publish the same heads";
const UNSTACKED: &str = "each listed stack branch lacks commits of the branch below it; sync the stack, which restacks and publishes it";
const FOREIGN: &str = "a push would drop commits that the local branch never held. Merge the fetched commit into its branch, then run pr-workflow stack push";

/// The stack of the checked-out branch from the bottom, as `gh-stack view --json` prints it.
#[derive(Deserialize)]
struct Stack {
    #[serde(rename = "currentBranch")]
    current_branch: String,
    branches: Vec<Member>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Member {
    name: String,
    #[serde(skip)]
    head: String,
    is_merged: bool,
    is_queued: bool,
    /// The branch below holds commits that this one lacks.
    needs_rebase: bool,
}

fn active_members(target: &Target, selected: Option<&str>) -> Result<Vec<Member>> {
    let output = stack_tool(target)?.args(["view", "--json"]).output()?;
    ensure!(
        output.status.success(),
        "gh-stack view --json failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let stack: Stack =
        serde_json::from_slice(&output.stdout).context("read the stack that gh-stack prints")?;
    ensure!(
        selected.is_none_or(|branch| branch == stack.current_branch),
        "the checkout changed during the restack; inspect the original stack before retrying"
    );
    let mut members = stack.branches;
    members.retain(|member| !member.is_merged);
    if let Some(bottom) = members.first_mut() {
        bottom.needs_rebase = false;
    }
    members.retain(|member| !member.is_queued);
    for member in &mut members {
        member.head = commit_of(&format!("refs/heads/{}", member.name))?;
    }
    Ok(members)
}

fn expected_heads(members: &[Member]) -> Vec<String> {
    members
        .iter()
        .map(|member| format!("{}:{}", member.name, member.head))
        .collect()
}

/// A branch that gh-stack pushes, compared with the head that the remote reports now.
struct Branch {
    name: String,
    advertised: Option<String>,
    /// Both heads, as a refusal shows them.
    heads: String,
    remote: Option<RemoteHead>,
}

/// Keep push URLs out of diagnostics because they can include credentials.
fn listed_heads(url: &str, references: &[String]) -> Result<BTreeMap<String, String>> {
    let output = super::Tool::Git
        .command()
        .args(["ls-remote", "--", url])
        .args(references)
        .output()
        .context("list the stack branches on a push destination")?;
    ensure!(
        output.status.success(),
        "git ls-remote failed for an origin push destination"
    );
    let listing = String::from_utf8(output.stdout).context("read remote branch names")?;
    let heads: BTreeMap<_, _> = listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, reference)| references.iter().any(|name| name == reference))
        .map(|(commit, reference)| (reference.to_owned(), commit.to_owned()))
        .collect();
    for commit in heads.values() {
        fetch_missing(url, commit)?;
    }
    Ok(heads)
}

/// Fetch the advertised commit without changing tracking branches or `FETCH_HEAD`.
fn fetch_missing(url: &str, commit: &str) -> Result<()> {
    ensure!(
        rules::shape_rules::commit_id(commit.as_bytes()) && commit.bytes().any(|byte| byte != b'0'),
        "the push destination advertised an invalid object ID"
    );
    if commit_of(commit).is_ok() {
        return Ok(());
    }
    let output = super::Tool::Git
        .command()
        .args([
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-progress",
            "--",
            url,
            commit,
        ])
        .output()
        .context("fetch a stack head from a push destination")?;
    ensure!(
        output.status.success() && commit_of(commit).is_ok(),
        "couldn't fetch the advertised commit {commit} from an origin push destination"
    );
    Ok(())
}

fn push_urls() -> Result<String> {
    let urls = git_output(&["remote", "get-url", "--push", "--all", "origin"])?;
    ensure!(!urls.trim().is_empty(), "origin has no push URL");
    Ok(urls)
}

/// Compare each branch with the commit at one push destination.
fn pushed_branches(members: &[Member], url: &str) -> Result<Vec<Branch>> {
    let root = checkout(&std::env::current_dir()?)?;
    let references: Vec<_> = members
        .iter()
        .map(|member| format!("refs/heads/{}", member.name))
        .collect();
    let remote_heads = listed_heads(url, &references)?;
    let compare = |(Member { name, head, .. }, reference): (&Member, &String)| {
        let remote = remote_heads.get(reference).map(String::as_str);
        let shown = remote.unwrap_or("no commit");
        Ok(Branch {
            advertised: remote.map(str::to_owned),
            heads: format!("{name}: {head} here, {shown} on the remote"),
            remote: remote
                .map(|remote| shared(&root, reference, remote))
                .transpose()?,
            name: name.clone(),
        })
    };
    members.iter().zip(&references).map(compare).collect()
}

/// Compare the fetched commit with the local branch and its history.
fn shared(root: &Path, local: &str, remote: &str) -> Result<RemoteHead> {
    Ok(RemoteHead {
        holds_local: is_ancestor(root, local, remote)?,
        held_locally: platform::signed_git::branch_held(root, local, remote)?,
    })
}

fn require_none<S: AsRef<str>>(evidence: &[S], cause: &str, next: String) -> Result<()> {
    require(evidence.is_empty(), || {
        let refusal = Refusal::new("pr.stack-publication", cause, next);
        let evidence = evidence.iter().map(S::as_ref);
        evidence.fold(refusal, Refusal::evidence)
    })
}

/// Check every destination before returning any that still need the stack.
/// The next step merges the first foreign commit into its branch or repeats the push.
fn refuse(
    target: &Target,
    members: &[Member],
    urls: &str,
    refused: fn(Option<RemoteHead>) -> bool,
) -> Result<Vec<String>> {
    let mut branches = Vec::new();
    let mut pending = Vec::new();
    for url in urls.lines() {
        let destination = pushed_branches(members, url)?;
        if destination.iter().any(|branch| unpublished(branch.remote)) {
            branches.extend(destination);
            pending.push(url.to_owned());
        }
    }
    branches.retain(|branch| refused(branch.remote));
    let foreign = branches
        .iter()
        .find(|branch| drops_foreign_commits(branch.remote));
    let (cause, next) = if let Some(branch) = foreign {
        let head = branch
            .advertised
            .as_deref()
            .context("missing remote commit")?;
        let switch = command(&["git", "switch", "--no-guess", "--", &branch.name]);
        (FOREIGN, format!("{switch} && git merge --no-edit {head}"))
    } else {
        let mut push = vec!["pr-workflow", "stack", "push", "--repo", &target.repo];
        let expected = expected_heads(members);
        for head in &expected {
            push.extend(["--expect-head", head]);
        }
        (UNPUBLISHED, command(&push))
    };
    let mut seen = BTreeSet::new();
    let heads = branches
        .iter()
        .map(|branch| branch.heads.as_str())
        .filter(|head| seen.insert(*head));
    require_none(&heads.collect::<Vec<_>>(), cause, next)?;
    Ok(pending)
}

pub(super) struct Restacked {
    lease: Lease,
    members: Vec<Member>,
    urls: String,
}

impl Restacked {
    pub(super) fn capture(target: &Target, lease: Lease, branch: Option<&str>) -> Result<Self> {
        Ok(Self {
            lease,
            members: active_members(target, branch)?,
            urls: push_urls()?,
        })
    }

    /// gh-stack reports a refused push of its `sync` as a warning and still exits 0.
    pub(super) fn require_published(self, target: &Target) -> Result<()> {
        refuse(target, &self.members, &self.urls, unpublished).map(drop)
    }
}

/// Give gh-stack one origin for both its fetch and its leased push.
/// Empty values reset Git's lists for the child process only.
fn one_origin(process: &mut std::process::Command, url: &str) {
    let settings = [
        ("remote.origin.url", ""),
        ("remote.origin.url", url),
        ("remote.origin.pushurl", ""),
        ("remote.origin.pushurl", url),
    ];
    process.env("GIT_CONFIG_COUNT", settings.len().to_string());
    for (index, (key, value)) in settings.into_iter().enumerate() {
        process.env(format!("GIT_CONFIG_KEY_{index}"), key);
        process.env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
}

fn push_one(target: &Target, lease: &Lease, url: &str) -> Result<()> {
    for mode in [None, Some("--push")] {
        let mut git = super::Tool::Git.command();
        one_origin(&mut git, url);
        let output = git
            .args(["remote", "get-url", "--all"])
            .args(mode)
            .arg("origin")
            .output()?;
        let resolved = String::from_utf8(output.stdout).context("read the scoped origin")?;
        ensure!(
            output.status.success() && resolved.lines().eq([url]),
            "Git couldn't isolate one push destination"
        );
    }
    let mut process = stack_tool(target)?;
    one_origin(&mut process, url);
    let output = process
        .env(super::STACK_TOKEN, &lease.token)
        .args(["push", "--remote", "origin"])
        .output()?;
    for stream in [output.stderr, output.stdout] {
        for line in String::from_utf8_lossy(&stream).lines() {
            let message = line.replace(url, "<origin>");
            if !message.contains("://") && !message.contains('@') {
                eprintln!("gh-stack: {message}");
            }
        }
    }
    ensure!(
        output.status.success(),
        "gh-stack push failed for a push destination"
    );
    Ok(())
}

/// Publishes the head of every active stack branch under the stack lease, without another restack.
/// gh-stack's `sync` leases its push only in the run that rebased, so running it again can't publish the rewritten heads.
/// The bottom branch may lack later trunk commits, because a moving trunk leaves the finished restack valid.
/// A lagging member comes after foreign commits, because the sync that restacks it would push over them.
pub(super) fn push(target: &Target, expected: &[String]) -> Result<()> {
    require_checkout(target)?;
    let stack = Restacked::capture(target, Lease::acquire()?, None)?;
    publish(target, &stack, expected)
}

pub(super) fn publish(target: &Target, stack: &Restacked, expected: &[String]) -> Result<()> {
    ensure!(
        expected.is_empty() || expected == expected_heads(&stack.members),
        "the stack heads changed since the refused push; inspect the current stack before publishing it"
    );
    let mut transaction = super::Tool::Git
        .command()
        .args(["update-ref", "--stdin", "--no-deref", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = push_locked(target, stack, &mut transaction);
    let status = transaction.wait()?;
    ensure!(
        status.success(),
        "couldn't hold the stack branches for publication"
    );
    result
}

/// gh-stack pushes names, so hold their Git locks from the restack check through readback.
/// Waiting for Git closes its input and aborts the transaction without updating any reference.
fn push_locked(target: &Target, stack: &Restacked, transaction: &mut Child) -> Result<()> {
    let members = stack.members.as_slice();
    let input = transaction.stdin.as_mut().context("open Git transaction")?;
    input.write_all(b"start\0")?;
    for member in members {
        let reference = format!("refs/heads/{}", member.name);
        write!(input, "verify {reference}\0{}\0", member.head)?;
    }
    input.write_all(b"prepare\0")?;
    let output = transaction
        .stdout
        .as_mut()
        .context("read Git transaction")?;
    let mut replies = BufReader::new(output).lines();
    for expected in ["start: ok", "prepare: ok"] {
        let reply = replies.next().transpose()?;
        ensure!(
            reply.as_deref() == Some(expected),
            "Git couldn't lock the stack"
        );
    }
    ensure!(
        members == active_members(target, None)?,
        "the stack changed before Git locked its branches"
    );
    let lagging = |member: &Member| member.needs_rebase.then(|| member.name.clone());
    let unstacked: Vec<_> = members.iter().filter_map(lagging).collect();
    ensure!(stack.urls == push_urls()?, "the push destinations changed");
    let pending = refuse(target, members, &stack.urls, drops_foreign_commits)?;
    let sync = ["pr-workflow", "stack", "sync", "--repo", &target.repo];
    require_none(&unstacked, UNSTACKED, command(&sync))?;
    let pushed = pending
        .iter()
        .try_for_each(|url| push_one(target, &stack.lease, url));
    refuse(target, members, &stack.urls, unpublished)?;
    pushed
}

#[cfg(test)]
mod tests {
    use super::fetch_missing;

    #[test]
    fn a_null_object_id_is_rejected_before_fetching() {
        let null = "0000000000000000000000000000000000000000";
        let error = fetch_missing("missing.git", null).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the push destination advertised an invalid object ID"
        );
    }
}
