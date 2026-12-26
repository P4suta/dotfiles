use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

#[path = "../../dotguard/tests/support/fixture_git.rs"]
mod fixture_git;

use fixture_git::fixture_process;

#[path = "../../dotfiles/tests/support/catalog.rs"]
mod catalog;

fn gh_directory() -> &'static tempfile::TempDir {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        for program in ["gh", "gh-stack", "git", "mise"] {
            let source = if matches!(program, "git" | "mise") {
                "gh"
            } else {
                program
            };
            let result = platform::process::command("rustc")
                .args(["--edition", "2024"])
                .arg(format!(
                    "{}/tests/fixtures/{source}.rs",
                    env!("CARGO_MANIFEST_DIR")
                ))
                .arg("-o")
                .arg(
                    directory
                        .path()
                        .join(format!("{program}{}", std::env::consts::EXE_SUFFIX)),
                )
                .status()
                .unwrap();
            assert!(result.success());
        }
        directory
    })
}

fn real_git() -> Result<PathBuf> {
    let name = format!("git{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH").context("fixture Git PATH")?)
        .map(|directory| directory.join(&name))
        .find(|path| path.is_file())
        .context("fixture real Git missing")
}

struct Fixture {
    directory: tempfile::TempDir,
    context_home: tempfile::TempDir,
    body: PathBuf,
    log: PathBuf,
    base: String,
    head: String,
    level: &'static str,
    always_pr: bool,
    reviewed: bool,
}

/// Run Git in a fixture checkout without the host's global hooks or identity.
fn git(directory: &std::path::Path, arguments: &[&str]) -> Result<String> {
    let output = fixture_git::command("git", &directory.join("gitconfig"))
        .current_dir(directory)
        .args(arguments)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

impl Fixture {
    /// A checkout whose head commit matches the PR head, with no CI matrix unless a test commits one.
    fn new(body: &str) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let context_home = tempfile::tempdir()?;
        let file = context_home.path().join("body.md");
        fs::write(&file, body)?;
        fs::write(directory.path().join("body.md"), body)?;
        let log = directory.path().join("gh.log");
        fs::write(
            directory.path().join("gitconfig"),
            "[user]\n\tname = Fixture\n\temail = fixture@example.com\n[commit]\n\tgpgsign = false\n",
        )?;
        git(
            directory.path(),
            &["init", "--quiet", "--initial-branch=feature"],
        )?;
        git(
            directory.path(),
            &["config", "--local", "user.name", "Fixture"],
        )?;
        git(
            directory.path(),
            &["config", "--local", "user.email", "fixture@example.com"],
        )?;
        fs::write(
            directory.path().join(".git/info/exclude"),
            "gitconfig\ngh.log\ngh-stack.log\n.config/\n.local/\nprose/\n",
        )?;
        git(
            directory.path(),
            &["commit", "--quiet", "--allow-empty", "-m", "base"],
        )?;
        let base_commit = git(directory.path(), &["rev-parse", "HEAD"])?;
        git(directory.path(), &["add", "body.md"])?;
        git(directory.path(), &["commit", "--quiet", "-m", "head"])?;
        git(
            directory.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/project.git",
            ],
        )?;
        let head = git(directory.path(), &["rev-parse", "HEAD"])?;
        // The verification gate of `ready` compares the head with its base branch and reads the installed shape catalog.
        for base in ["main", "parent", "bottom"] {
            git(
                directory.path(),
                &[
                    "update-ref",
                    &format!("refs/remotes/origin/{base}"),
                    &base_commit,
                ],
            )?;
        }
        catalog::install(directory.path())?;
        Ok(Self {
            directory,
            context_home,
            body: file,
            log,
            base: base_commit,
            head,
            level: "medium",
            always_pr: false,
            reviewed: true,
        })
    }

    fn command(&self, operation: &str) -> Result<Command> {
        self.command_for_repo(operation, "owner/project")
    }

    fn command_for_repo(&self, operation: &str, repo: &str) -> Result<Command> {
        let root = self.directory.path();
        if git(root, &["remote"])?
            .lines()
            .any(|remote| remote == "origin")
        {
            git(
                root,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    &format!("https://github.com/{repo}.git"),
                ],
            )?;
        }
        self.command_at_repo(operation, repo, true)
    }

    fn command_at_repo(
        &self,
        operation: &str,
        repo: &str,
        legacy_assessment: bool,
    ) -> Result<Command> {
        let root = self.directory.path();
        let public = fs::read_to_string(self.signing_key()?.with_extension("pub"))?;
        // pr-workflow refuses a malformed repository before it reads an assessment, so none gets stored for one.
        let plain = repo.split_once('/').is_some_and(|(owner, name)| {
            !owner.is_empty()
                && !owner.starts_with('.')
                && !owner.contains(':')
                && !name.contains('/')
        });
        let assessment = if !legacy_assessment
            || !plain
            || operation == "start"
            || operation == "assess"
            || operation.starts_with("issue ")
        {
            None
        } else {
            Some(self.assessment(root, repo, &self.base, "HEAD")?.0)
        };
        if assessment.is_some() && self.body.exists() {
            fs::write(
                &self.body,
                Fixture::normalized_body(&fs::read_to_string(&self.body)?),
            )?;
        }
        let live_body = fs::read_to_string(if self.body.exists() {
            self.body.clone()
        } else {
            root.join("body.md")
        })?;
        let mut paths = vec![gh_directory().path().to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").context("PATH")?,
        ));
        let mut command =
            fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), self.directory.path());
        command
            .current_dir(self.directory.path())
            .env("PATH", std::env::join_paths(paths)?)
            .env(
                "PROSE_CONFIG",
                concat!(env!("CARGO_MANIFEST_DIR"), "/../../home/dot_config/prose"),
            )
            .env("PROSE_RUNTIME", self.directory.path().join("prose"))
            .env("HOME", self.directory.path())
            .env("USERPROFILE", self.directory.path())
            .env("GH_FIXTURE_LOG", &self.log)
            .env("GH_FIXTURE_HEAD", &self.head)
            .env("PWF_FIXTURE_REAL_GIT", real_git()?)
            .env("GH_FIXTURE_BASE", &self.base)
            .env("GH_FIXTURE_VIEW", serde_json::json!({
                "title":"fix: preserve edits","body":live_body,
                "state":"OPEN","isDraft":true
            }).to_string())
            .env("GH_FIXTURE_LEVEL", self.level)
            .env("GH_FIXTURE_ALWAYS_PR", self.always_pr.to_string())
            .env("GH_FIXTURE_SIGNING_KEYS", serde_json::json!([{"id":17,"key":public.trim()}]).to_string())
            .env(
                "GH_STACK_FIXTURE_LOG",
                self.directory.path().join("gh-stack.log"),
            )
            .env_remove("DOTGUARD_STACK")
            .env("GH_FIXTURE_USER", r#"{"login":"34dipity","id":42543015}"#)
            .env("GH_FIXTURE_REPOSITORY", serde_json::json!({
                "id":37,"full_name":repo,"owner":{"login":repo.split('/').next().unwrap_or_default(),"id":1},"fork":false,"default_branch":"main"
            }).to_string())
            .args(operation.split_whitespace())
            .args(["--repo", repo]);
        if let Some(assessment) = assessment {
            command.env("GH_FIXTURE_ASSESSMENT", serde_json::to_string(&assessment)?);
        }
        if self.reviewed {
            command.env("GH_FIXTURE_DEFAULT_REVIEW", "true");
        }
        if operation == "start" {
            command
                .env("HOME", self.context_home.path())
                .env("USERPROFILE", self.context_home.path());
        }
        Ok(command)
    }

    /// The public body carries no assessment data or review controls.
    fn normalized_body(body: &str) -> String {
        format!("{}\n", body.trim_end())
    }

    /// Signs the fixture assessment of `head` and stores it where pr-workflow reads it.
    /// Returns the signed object and the public signing key.
    fn assessment(
        &self,
        root: &std::path::Path,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<(String, String)> {
        let key = self.signing_key()?;
        for (name, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.com"),
            ("gpg.format", "ssh"),
            ("gpg.ssh.program", "ssh-keygen"),
            (
                "user.signingkey",
                key.to_str().context("fixture signing key path")?,
            ),
        ] {
            git(root, &["config", "--local", name, value])?;
        }
        let head = git(root, &["rev-parse", head])?;
        let base = git(root, &["merge-base", base, &head])?;
        let tree = git(root, &["rev-parse", &format!("{head}^{{tree}}")])?;
        let changed = git(
            root,
            &["diff", "--name-only", "--no-renames", &base, &head, "--"],
        )?;
        let path = changed
            .lines()
            .next()
            .context("fixture assessment requires an actual changed path")?;
        let diff = fixture_git::command("git", &self.directory.path().join("gitconfig"))
            .current_dir(root)
            .args([
                "--no-pager",
                "--no-replace-objects",
                "diff",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                &base,
                &head,
                "--",
            ])
            .output()?;
        anyhow::ensure!(diff.status.success(), "fixture diff capture failed");
        let severe = matches!(self.level, "high" | "critical").then(|| serde_json::json!({
            "ground":"authorization_boundary",
            "consequence":"A privileged operation could expose the complete fixture repository.", "consequence_kind":if self.level == "critical" { "catastrophic" } else { "severe" },
            "likelihood":"The changed interface is directly reachable by an untrusted caller.", "likelihood_kind":"exposed",
            "blast_radius":"Every fixture account would be affected by the privileged operation.", "blast_radius_kind":"systemic",
            "rollback":"An exposed credential cannot be recalled after publication.", "rollback_kind":"irreversible"
        }));
        let diff_sha256 = platform::build_inputs::hex(&Sha256::digest(&diff.stdout));
        let statement = serde_json::json!({
            "schema":1,"signer":"34dipity","binding":{"repository":repo,"base":base,"head":head,"diff_sha256":diff_sha256},
            "assessment":{"level":self.level,"model":"fixture model","rationale":"The actual committed fixture change has the selected consequence scope.","evidence":[{"path":path,"change":"The actual committed file changed at this exact head."}],"severe":severe,"finding_dispositions":[]},"history":null
        });
        let signed =
            platform::signed_git::create(root, &head, &tree, &serde_json::to_vec(&statement)?)?;
        for home in [self.directory.path(), self.context_home.path()] {
            pr_workflow::store_assessment(
                home,
                repo,
                &head,
                &diff_sha256,
                &signed.object,
                &signed.raw,
            )?;
        }
        Ok((
            signed.object,
            fs::read_to_string(key.with_extension("pub"))?,
        ))
    }

    fn signing_key(&self) -> Result<PathBuf> {
        let key = self.context_home.path().join("signing-key");
        if !key.exists() {
            let output = platform::tool::Tool::SshKeygen
                .command()
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(&key)
                .output()?;
            anyhow::ensure!(
                output.status.success(),
                "fixture signing key: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(key)
    }

    fn assessment_records(
        &self,
        root: &std::path::Path,
        repo: &str,
        heads: &[(&str, &str)],
    ) -> Result<String> {
        let mut records = Vec::new();
        for (head, base) in heads {
            let head = git(root, &["rev-parse", head])?;
            let (packet, _) = self.assessment(root, repo, base, &head)?;
            records.push(format!("{head}={}", serde_json::to_string(&packet)?));
        }
        Ok(records.join("\n"))
    }

    fn sibling_head(&self, label: &str) -> Result<String> {
        let root = self.directory.path();
        let tree = git(root, &["rev-parse", "HEAD^{tree}"])?;
        let base = git(root, &["rev-parse", "origin/main"])?;
        git(root, &["commit-tree", &tree, "-p", &base, "-m", label])
    }

    fn personal_command(&self, operation: &str) -> Result<Command> {
        self.personal_command_with_assessment(operation, true)
    }

    fn personal_command_with_assessment(
        &self,
        operation: &str,
        legacy_assessment: bool,
    ) -> Result<Command> {
        let mut command = if legacy_assessment {
            self.command_for_repo(operation, "34dipity/project")?
        } else {
            self.command_at_repo(operation, "34dipity/project", false)?
        };
        command
            .env("GH_FIXTURE_REPOSITORY", serde_json::json!({
                "id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},"fork":false,"default_branch":"main"
            }).to_string())
            .env("GH_FIXTURE_ISSUE", serde_json::json!({
                "number":23,"title":"Preserve edits","body":"The original input must survive edits.",
                "state":"open","html_url":"https://github.com/34dipity/project/issues/23"
            }).to_string());
        if operation == "start" {
            self.prepare_context_signer(&mut command)?;
            command.args(["--path", "body.md"]);
        }
        Ok(command)
    }

    fn prepare_context_signer(&self, command: &mut Command) -> Result<()> {
        let key = self.signing_key()?;
        let public = fs::read_to_string(key.with_extension("pub"))?;
        git(
            self.directory.path(),
            &["config", "--local", "gpg.format", "ssh"],
        )?;
        git(
            self.directory.path(),
            &[
                "config",
                "--local",
                "user.signingkey",
                key.to_str().context("fixture signing key path")?,
            ],
        )?;
        git(
            self.directory.path(),
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/34dipity/project.git",
            ],
        )?;
        git(
            self.directory.path(),
            &[
                "config",
                "--local",
                "url.https://github.com/34dipity/project.git.insteadOf",
                "https://github.com/34dipity/project.git",
            ],
        )?;
        assert!(
            platform::issue_context::git(
                self.directory.path(),
                &["remote", "get-url", "origin"],
                None
            )?
            .trim()
                == "https://github.com/34dipity/project.git",
            "parent fixture origin must match the isolated child without ambient rewrites"
        );
        command
            .env("HOME", self.context_home.path())
            .env("USERPROFILE", self.context_home.path())
            .env(
                "GH_FIXTURE_SIGNING_KEYS",
                serde_json::json!([{"id":17,"key":public.trim()}]).to_string(),
            );
        Ok(())
    }

    fn document(&self, operation: &str, title: &str) -> Result<Output> {
        Ok(self
            .command(operation)?
            .args(["--title", title, "--body-file"])
            .arg(&self.body)
            .args(if operation == "create" {
                vec!["--head", "feature"]
            } else if operation == "edit" {
                vec!["--pr", "17"]
            } else {
                vec![]
            })
            .output()?)
    }

    fn pause(&self, marker: &str) -> Result<()> {
        let state = self.directory.path().join(".local/state/coderabbit-guard");
        fs::create_dir_all(&state)?;
        fs::write(state.join(marker), "owner pause")?;
        Ok(())
    }

    fn log(&self) -> Result<String> {
        Ok(fs::read_to_string(&self.log)?)
    }
}

const FORK_SOURCE: &str = "contributor/project";
const FORK_TARGET: &str = "34dipity/project";

struct ForkFixture {
    fixture: Fixture,
}

impl ForkFixture {
    fn new() -> Result<Self> {
        let fixture = Fixture::new(BODY)?;
        let root = fixture.directory.path();
        let key = fixture.signing_key()?;
        for (name, value) in [
            ("gpg.format", "ssh"),
            ("gpg.ssh.program", "ssh-keygen"),
            (
                "user.signingkey",
                key.to_str().context("fork signing key path")?,
            ),
        ] {
            git(root, &["config", "--local", name, value])?;
        }
        let origin = format!("https://github.com/{FORK_SOURCE}.git");
        git(root, &["remote", "set-url", "origin", &origin])?;
        git(
            root,
            &[
                "config",
                "--local",
                &format!("url.{origin}.insteadOf"),
                &origin,
            ],
        )?;
        Ok(Self { fixture })
    }

    fn repositories(source: &serde_json::Value) -> String {
        let target = serde_json::json!({
            "id":37,"full_name":FORK_TARGET,"owner":{"login":"34dipity","id":42_543_015},
            "fork":false,"default_branch":"main"
        });
        format!("repos/{FORK_TARGET}={target}\nrepos/{FORK_SOURCE}={source}")
    }

    fn source() -> serde_json::Value {
        serde_json::json!({
            "id":38,"full_name":FORK_SOURCE,"owner":{"login":"contributor","id":19},
            "fork":true,"source":{"id":37,"full_name":FORK_TARGET},"default_branch":"main"
        })
    }

    fn branches(&self, head: &str) -> String {
        format!(
            "repos/{FORK_TARGET}/branches/main={}\nrepos/{FORK_SOURCE}/branches/feature={}",
            serde_json::json!({"name":"main","commit":{"sha":self.fixture.base}}),
            serde_json::json!({"name":"feature","commit":{"sha":head}})
        )
    }

    fn command(&self, operation: &str) -> Result<Command> {
        let mut command = self
            .fixture
            .command_at_repo(operation, FORK_TARGET, false)?;
        let body = fs::read_to_string(&self.fixture.body)?;
        command
            .env("HOME", self.fixture.context_home.path())
            .env("USERPROFILE", self.fixture.context_home.path())
            .env(
                "GH_FIXTURE_REPOSITORIES",
                Self::repositories(&Self::source()),
            )
            .env("GH_FIXTURE_BRANCHES", self.branches(&self.fixture.head))
            .env(
                "GH_FIXTURE_ISSUE",
                serde_json::json!({
                    "number":23,"title":"Preserve edits","body":"Preserve the original input.",
                    "state":"open","html_url":format!("https://github.com/{FORK_TARGET}/issues/23")
                })
                .to_string(),
            )
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits","body":body,"state":"OPEN","isDraft":true,
                    "headRefName":"feature","headRepository":{"name":"project"},
                    "headRepositoryOwner":{"login":"contributor"},"isCrossRepository":true
                })
                .to_string(),
            );
        Ok(command)
    }

    fn assess(&self) -> Result<()> {
        let input = self.fixture.context_home.path().join("assessment.json");
        fs::write(
            &input,
            serde_json::to_vec(&serde_json::json!({
                "level":"medium","model":"fixture model",
                "rationale":"The committed input changes within the reversible fixture scope.",
                "evidence":[{"path":"body.md","change":"The original committed input changed."}],
                "severe":null,"finding_dispositions":[]
            }))?,
        )?;
        let result = self
            .command("assess")?
            .args(["--base", &self.fixture.base, "--assessment-file"])
            .arg(&input)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("saved in owner-local state"),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        fs::write(&self.fixture.body, Fixture::normalized_body(BODY))?;
        Ok(())
    }

    fn create(&self, head: &str) -> Result<Command> {
        let mut command = self.command("create")?;
        command
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&self.fixture.body)
            .args(["--head", head, "--base", "main", "--issue", "23"]);
        Ok(command)
    }

    fn clone_into(&self, parent: &std::path::Path) -> Result<PathBuf> {
        let root = parent.join("checkout");
        git(
            self.fixture.directory.path(),
            &[
                "clone",
                "--quiet",
                "--no-local",
                self.fixture
                    .directory
                    .path()
                    .to_str()
                    .context("fork checkout path")?,
                root.to_str().context("fork clone path")?,
            ],
        )?;
        git(
            &root,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("https://github.com/{FORK_SOURCE}.git"),
            ],
        )?;
        Ok(root)
    }
}

#[test]
fn ordinary_fork_publication_needs_no_authored_assessment() -> Result<()> {
    let fixture = ForkFixture::new()?;
    fs::write(
        &fixture.fixture.body,
        Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n")),
    )?;
    let output = fixture.create("feature")?.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for operation in ["check", "edit", "ready"] {
        let mut command = fixture.command(operation)?;
        command.args(["--pr", "17", "--issue", "23"]);
        if operation == "edit" {
            command
                .args(["--title", "fix: preserve edits", "--body-file"])
                .arg(&fixture.fixture.body);
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{operation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let complete = fixture
        .command("check")?
        .args(["--pr", "17", "--issue", "23", "--final"])
        .output()?;
    assert!(
        complete.status.success(),
        "{}",
        String::from_utf8_lossy(&complete.stderr)
    );
    let unreviewed = fixture
        .command("check")?
        .args(["--pr", "17", "--issue", "23", "--final"])
        .env_remove("GH_FIXTURE_DEFAULT_REVIEW")
        .output()?;
    assert!(!unreviewed.status.success());
    assert!(
        String::from_utf8_lossy(&unreviewed.stderr).contains("CodeRabbit"),
        "{}",
        String::from_utf8_lossy(&unreviewed.stderr)
    );
    let moved = fixture
        .create("feature")?
        .env(
            "GH_FIXTURE_BRANCHES",
            fixture.branches(&fixture.fixture.base),
        )
        .output()?;
    assert!(!moved.status.success());
    assert!(
        String::from_utf8_lossy(&moved.stderr).contains("actual fork head branch differs"),
        "{}",
        String::from_utf8_lossy(&moved.stderr)
    );
    assert!(
        !fixture
            .fixture
            .context_home
            .path()
            .join(".local/state/pr-workflow/assessments")
            .exists()
    );
    Ok(())
}

#[test]
fn ordinary_personal_publication_keeps_its_issue_context_without_assessments() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    fs::write(
        &fixture.body,
        Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n")),
    )?;
    let started = fixture
        .personal_command_with_assessment("start", false)?
        .args(["--issue", "23"])
        .output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let mut create = fixture.personal_command_with_assessment("create", false)?;
    fixture.prepare_context_signer(&mut create)?;
    let output = create
        .args([
            "--issue",
            "23",
            "--head",
            "feature",
            "--base",
            "main",
            "--title",
            "fix: preserve edits",
            "--body-file",
        ])
        .arg(&fixture.body)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !fixture
            .context_home
            .path()
            .join(".local/state/pr-workflow/assessments")
            .exists()
    );
    Ok(())
}

#[test]
fn fork_sources_publish_assessed_heads_without_rewriting_origin() -> Result<()> {
    let fixture = ForkFixture::new()?;
    let root = fixture.fixture.directory.path();
    let origin = git(root, &["remote", "get-url", "origin"])?;
    fixture.assess()?;
    fs::write(
        &fixture.fixture.body,
        format!(
            "{}\nCloses #23.\n",
            fs::read_to_string(&fixture.fixture.body)?
        ),
    )?;
    for head in ["feature", "contributor:feature"] {
        let output = fixture.create(head)?.output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(git(root, &["remote", "get-url", "origin"])?, origin);
    }
    let live = fixture
        .command("check")?
        .args(["--pr", "17", "--issue", "23"])
        .output()?;
    assert!(
        live.status.success(),
        "{}",
        String::from_utf8_lossy(&live.stderr)
    );
    let log = fixture.fixture.log()?;
    assert_eq!(log.matches("\ncreate\n").count(), 2);
    assert_eq!(log.matches("\ncontributor:feature\n").count(), 2);
    assert!(log.contains(&format!("repos/{FORK_TARGET}")));
    assert!(log.contains(&format!("repos/{FORK_SOURCE}")));
    Ok(())
}

#[test]
fn fork_publication_refuses_mismatched_owner_head_and_unknown_source_metadata() -> Result<()> {
    let fixture = ForkFixture::new()?;
    fixture.assess()?;
    fs::write(
        &fixture.fixture.body,
        format!(
            "{}\nCloses #23.\n",
            fs::read_to_string(&fixture.fixture.body)?
        ),
    )?;
    let wrong_owner = fixture.create("other:feature")?.output()?;
    assert!(!wrong_owner.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_owner.stderr).contains("qualified PR head owner differs")
    );
    let wrong_head = fixture
        .create("contributor:feature")?
        .env(
            "GH_FIXTURE_BRANCHES",
            fixture.branches(&fixture.fixture.base),
        )
        .output()?;
    assert!(!wrong_head.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_head.stderr).contains("actual fork head branch differs")
    );
    let mut unknown = ForkFixture::source();
    unknown
        .as_object_mut()
        .context("fork source object")?
        .remove("source");
    let missing_network = fixture
        .create("contributor:feature")?
        .env(
            "GH_FIXTURE_REPOSITORIES",
            ForkFixture::repositories(&unknown),
        )
        .output()?;
    assert!(!missing_network.status.success());
    assert!(
        String::from_utf8_lossy(&missing_network.stderr)
            .contains("fork network metadata is missing")
    );
    for source in [
        serde_json::Value::Null,
        serde_json::json!({
            "id":38,"full_name":FORK_SOURCE,"owner":{"login":"other","id":19},
            "fork":true,"source":{"id":37,"full_name":FORK_TARGET}
        }),
    ] {
        let output = fixture
            .create("contributor:feature")?
            .env(
                "GH_FIXTURE_REPOSITORIES",
                ForkFixture::repositories(&source),
            )
            .output()?;
        assert!(!output.status.success());
        refusal(&output);
    }
    fixture.fixture.assessment(
        fixture.fixture.directory.path(),
        FORK_TARGET,
        &fixture.fixture.base,
        "HEAD",
    )?;
    fs::write(
        &fixture.fixture.body,
        Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n")),
    )?;
    let legacy = fixture.create("contributor:feature")?.output()?;
    assert!(!legacy.status.success());
    assert!(
        String::from_utf8_lossy(&legacy.stderr)
            .contains("assessment source and destination identities are stale or mismatched")
    );
    assert!(!fixture.fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn fork_live_documents_refuse_mismatched_source_metadata() -> Result<()> {
    let fixture = ForkFixture::new()?;
    fixture.assess()?;
    for fields in [
        serde_json::json!({"headRepositoryOwner":{"login":"other"}}),
        serde_json::json!({"headRepository":{"name":"other"}}),
        serde_json::json!({"headRefName":"missing"}),
        serde_json::json!({"isCrossRepository":false}),
        serde_json::json!({"headRepository":null}),
    ] {
        let mut view = serde_json::json!({
            "title":"fix: preserve edits","body":fs::read_to_string(&fixture.fixture.body)?,
            "state":"OPEN","isDraft":true,"headRefName":"feature", "headRepository":{"name":"project"},
            "headRepositoryOwner":{"login":"contributor"},"isCrossRepository":true
        });
        view.as_object_mut()
            .context("fork live view")?
            .extend(fields.as_object().context("fork live control")?.clone());
        let output = fixture
            .command("check")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?;
        assert!(!output.status.success());
        refusal(&output);
    }
    assert!(!fixture.fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn copied_git_commits_do_not_authorize_an_unrelated_repository_network() -> Result<()> {
    let fixture = ForkFixture::new()?;
    fixture.assess()?;
    let parent = tempfile::tempdir()?;
    let copied = fixture.clone_into(parent.path())?;
    assert_eq!(git(&copied, &["rev-parse", "HEAD"])?, fixture.fixture.head);
    let unrelated = "other/project";
    git(
        &copied,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("https://github.com/{unrelated}.git"),
        ],
    )?;
    let repositories = ForkFixture::repositories(&ForkFixture::source());
    let repositories = format!(
        "{repositories}\nrepos/{unrelated}={}",
        serde_json::json!({
            "id":99,"full_name":unrelated,"owner":{"login":"other","id":21},"fork":false
        })
    );
    let output = fixture
        .create("other:feature")?
        .current_dir(&copied)
        .env("GH_FIXTURE_REPOSITORIES", repositories)
        .output()?;
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("do not share a verified repository network")
    );
    assert_eq!(git(&copied, &["rev-parse", "HEAD"])?, fixture.fixture.head);
    assert!(!fixture.fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn fork_sources_keep_personal_target_issue_authority() -> Result<()> {
    let fixture = ForkFixture::new()?;
    let missing = fixture
        .command("start")?
        .args(["--path", "body.md"])
        .output()?;
    assert!(!missing.status.success());
    assert_eq!(rule(&missing), "pr.issue");
    let accepted = fixture
        .command("start")?
        .args(["--issue", "23", "--path", "body.md"])
        .output()?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let manifest = platform::issue_context::local_for(
        fixture.fixture.directory.path(),
        fixture.fixture.context_home.path(),
    )?;
    assert_eq!(manifest.receipts.len(), 1);
    assert!(manifest.receipts[0].context.destination.required);
    assert_eq!(
        manifest.receipts[0].context.destination.repository,
        FORK_TARGET
    );
    let closed = fixture.command("start")?.args(["--issue", "23", "--path", "body.md"])
        .env("GH_FIXTURE_ISSUE", serde_json::json!({
            "number":23,"title":"Preserve edits","body":"Preserve the original input.","state":"closed",
            "html_url":format!("https://github.com/{FORK_TARGET}/issues/23")
        }).to_string()).output()?;
    assert!(!closed.status.success());
    assert_eq!(rule(&closed), "pr.issue");
    assert_eq!(
        git(
            fixture.fixture.directory.path(),
            &["remote", "get-url", "origin"]
        )?,
        format!("https://github.com/{FORK_SOURCE}.git")
    );
    assert!(!fixture.fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn issue_contexts_stay_in_owner_local_state_and_never_reach_a_clone() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let variables: Vec<_> = start
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    let started = start.output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    assert!(!root.join(".pr-workflow").exists());
    fs::write(root.join("body.md"), "Prior checked implementation.\n")?;
    git(&root, &["add", "body.md"])?;
    git(
        &root,
        &["commit", "--quiet", "-m", "checked implementation"],
    )?;
    let parent = tempfile::tempdir()?;
    let fresh = parent.path().join("checkout");
    git(
        &root,
        &[
            "clone",
            "--quiet",
            "--no-local",
            root.to_str().context("fixture checkout path")?,
            fresh.to_str().context("fresh clone path")?,
        ],
    )?;
    let origin = "https://github.com/34dipity/project.git";
    git(&fresh, &["remote", "set-url", "origin", origin])?;
    git(
        &fresh,
        &[
            "config",
            "--local",
            &format!("url.{origin}.insteadOf"),
            origin,
        ],
    )?;
    let home = tempfile::tempdir()?;
    assert!(platform::issue_context::local_for(&fresh, home.path()).is_err());
    fs::write(fresh.join("body.md"), "Fresh change.\n")?;
    let check = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &fresh)
        .current_dir(&fresh)
        .envs(variables.iter().cloned())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .arg("change-check")
        .output()?;
    assert!(!check.status.success());
    assert_eq!(rule(&check), "pr.issue-context");
    assert!(String::from_utf8_lossy(&check.stderr).contains("checked issue context missing"));
    Ok(())
}

/// The refusal record a failed run ends with, checked as plain JSON so the format stands on its own.
fn refusal(output: &Output) -> serde_json::Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr.lines().last().unwrap_or_default();
    let json = line
        .strip_prefix("dotfiles-refusal/2 ")
        .unwrap_or_else(|| panic!("no refusal record: {stderr}"));
    let record: serde_json::Value = serde_json::from_str(json).unwrap();
    let object = record.as_object().unwrap();
    assert_eq!(
        object.keys().map(String::as_str).collect::<Vec<_>>(),
        ["bypass", "cause", "evidence", "next", "rule"],
        "{line}"
    );
    for key in ["rule", "cause", "next"] {
        assert!(
            record[key]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{key}: {line}"
        );
    }
    assert!(!record["next"].as_str().unwrap().contains('\n'), "{line}");
    let evidence = record["evidence"].as_array().unwrap();
    assert!(
        !evidence.is_empty()
            && evidence
                .iter()
                .all(|item| item.as_str().is_some_and(|text| !text.trim().is_empty())),
        "{line}"
    );
    assert!(
        record["bypass"].is_null(),
        "pr-workflow has no bypass: {line}"
    );
    assert!(
        platform::refusal::Refusal::find(&stderr).is_some_and(|parsed| parsed.is_complete()),
        "{line}"
    );
    record
}

#[test]
fn every_refusal_ends_with_one_complete_record_naming_its_rule() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");

    let fixture = Fixture::new(BODY)?;
    assert_eq!(
        rule(&fixture.document("check", "Repair edits")?),
        "pr.title"
    );
    let fixture = Fixture::new(" \n")?;
    let output = fixture.document("check", "fix: preserve edits")?;
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.body");
    assert!(
        record["next"]
            .as_str()
            .unwrap()
            .starts_with("pr-workflow check --repo owner/project --title 'fix: preserve edits'"),
        "{record}"
    );

    let fixture = Fixture::new(&closed)?;
    assert_eq!(
        rule(&fixture.personal_command("start")?.output()?),
        "pr.issue"
    );
    let fixture = Fixture::new(BODY)?;
    let output = fixture
        .personal_command("create")?
        .args([
            "--issue",
            "23",
            "--title",
            "fix: preserve edits",
            "--body-file",
        ])
        .arg(&fixture.body)
        .args(["--head", "feature"])
        .output()?;
    assert_eq!(rule(&output), "pr.body");

    let fixture = Fixture::new(&closed)?;
    let output = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .env(
            "GH_FIXTURE_HEADERS",
            "HTTP/2.0 200 OK\nX-Ratelimit-Remaining: 9\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core",
        )
        .output()?;
    assert_eq!(rule(&output), "pr.quota");
    let output = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .env("GH_FIXTURE_FAILURE", "user")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env_remove("DOPPLER_TOKEN")
        .output()?;
    assert_eq!(rule(&output), "pr.auth");
    Ok(())
}

fn rule(output: &Output) -> String {
    refusal(output)["rule"].as_str().unwrap().to_owned()
}

fn local_command(
    root: &std::path::Path,
    home: &std::path::Path,
    arguments: &[&str],
) -> Result<Command> {
    let (action, arguments) = arguments
        .split_first()
        .context("local fixture command missing")?;
    let mut paths = vec![gh_directory().path().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").context("PATH")?,
    ));
    let mut command = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), root);
    command
        .current_dir(root)
        .env("PATH", std::env::join_paths(paths)?)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("PWF_FIXTURE_REAL_GIT", real_git()?)
        .env("GH_FIXTURE_LOG", home.join("offline-gh.log"))
        .env("GH_FIXTURE_FAILURE", "user")
        .env(
            "PROSE_CONFIG",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../home/dot_config/prose"),
        )
        .env("PROSE_RUNTIME", home.join("prose"))
        .args(["local", *action])
        .arg("--root")
        .arg(root)
        .args(arguments);
    Ok(command)
}

fn offline_context_check(root: &std::path::Path, home: &std::path::Path) -> Result<Output> {
    let configured = local_command(root, home, &["check"])?;
    let variables: Vec<_> = configured
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    Ok(
        fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), root)
            .current_dir(root)
            .envs(variables)
            .arg("change-check")
            .output()?,
    )
}

fn commit_first_local_source(root: &std::path::Path) -> Result<()> {
    fs::write(
        root.join("gitconfig"),
        "[user]\n\tname = Fixture\n\temail = fixture@example.com\n[commit]\n\tgpgsign = false\n",
    )?;
    fs::write(root.join(".git/info/exclude"), "gitconfig\n")?;
    git(root, &["config", "--local", "user.name", "Fixture"])?;
    git(
        root,
        &["config", "--local", "user.email", "fixture@example.com"],
    )?;
    git(root, &["add", "main.rs"])?;
    git(root, &["commit", "--quiet", "-m", "first real source"])?;
    assert!(matches!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Commit { .. }
    ));
    Ok(())
}

#[test]
fn a_new_local_project_prepares_unborn_scoped_work_without_github() -> Result<()> {
    let project = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    let root = project.path();
    let init = local_command(root, home.path(), &["init"])?.output()?;
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home.path()).is_err()
    );
    let body = home.path().join("local-issue.md");
    fs::write(
        &body,
        "Preserve the original input during local development.\n",
    )?;
    let created = local_command(
        root,
        home.path(),
        &["create", "--title", "Preserve local inputs", "--body-file"],
    )?
    .arg(&body)
    .output()?;
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let selected = local_command(
        root,
        home.path(),
        &["select", "--issue", "1", "--path", "main.rs"],
    )?
    .output()?;
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home.path())?;
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    let checked = local_command(root, home.path(), &["check"])?.output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let authoritative = offline_context_check(root, home.path())?;
    assert!(
        authoritative.status.success(),
        "{}",
        String::from_utf8_lossy(&authoritative.stderr)
    );
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("outside.rs")], home.path())
            .is_err()
    );
    let published = local_command(root, home.path(), &["status"])?.output()?;
    assert!(published.status.success());
    assert!(String::from_utf8_lossy(&published.stdout).contains("Preserve local inputs"));
    commit_first_local_source(root)?;
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("outside.rs")], home.path())
            .is_err()
    );
    let first_head = git(root, &["rev-parse", "HEAD"])?;
    let unrelated = git(
        root,
        &[
            "commit-tree",
            "HEAD^{tree}",
            "-m",
            "unrelated fixture source",
        ],
    )?;
    git(root, &["update-ref", "refs/heads/main", &unrelated])?;
    let lost = platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home.path())
        .expect_err("an unrelated head must refuse the local issue edit");
    let lost = format!("{lost:#}");
    assert!(
        lost.contains(&format!(
            "local issue source {first_head} is not an ancestor of main at {unrelated}"
        )) && !lost.contains("signed-evidence Git failed"),
        "{lost}"
    );
    git(root, &["update-ref", "refs/heads/main", &first_head])?;
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home.path())?;
    assert!(!home.path().join("offline-gh.log").exists());
    assert!(!root.join(".pr-workflow").exists());
    Ok(())
}

#[test]
fn an_initial_local_import_previews_existing_artifacts_without_granting_authority() -> Result<()> {
    let project = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    let root = project.path();
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    assert!(
        local_command(root, home.path(), &["init"])?
            .output()?
            .status
            .success()
    );
    let body = home.path().join("issue.md");
    fs::write(
        &body,
        "Preserve the existing source during its initial import.\n",
    )?;
    assert!(
        local_command(
            root,
            home.path(),
            &[
                "create",
                "--title",
                "Preserve initial source",
                "--body-file"
            ]
        )?
        .arg(body)
        .output()?
        .status
        .success()
    );
    git(root, &["add", "main.rs"])?;
    let late = local_command(
        root,
        home.path(),
        &["select", "--issue", "1", "--path", "main.rs"],
    )?
    .output()?;
    assert!(!late.status.success());
    assert!(String::from_utf8_lossy(&late.stderr).contains("late local selection"));
    let preview = local_command(
        root,
        home.path(),
        &["import-preview", "--issue", "1", "--path", "main.rs"],
    )?
    .output()?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
    assert_eq!(plan["paths"], serde_json::json!(["main.rs"]));
    assert_eq!(plan["tree"], git(root, &["write-tree"])?);
    assert_eq!(
        plan["snapshot"].as_str().context("snapshot digest")?.len(),
        64
    );
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home.path()).is_err()
    );
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    assert!(!home.path().join("offline-gh.log").exists());
    Ok(())
}

struct InitialImportFixture {
    project: tempfile::TempDir,
    home: tempfile::TempDir,
}

impl InitialImportFixture {
    fn new() -> Result<Self> {
        let fixture = Self::prepared()?;
        let root = fixture.project.path();
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        git(root, &["add", "main.rs"])?;
        Ok(fixture)
    }

    fn prepared() -> Result<Self> {
        let fixture = Self {
            project: tempfile::tempdir()?,
            home: tempfile::tempdir()?,
        };
        assert!(fixture.command(&["init"])?.output()?.status.success());
        let body = fixture.home.path().join("issue.md");
        fs::write(
            &body,
            "Preserve the imported source and permit future scoped repairs.\n",
        )?;
        let created = fixture
            .command(&[
                "create",
                "--title",
                "Preserve initial source",
                "--body-file",
            ])?
            .arg(body)
            .output()?;
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        Ok(fixture)
    }

    fn command(&self, arguments: &[&str]) -> Result<Command> {
        local_command(self.project.path(), self.home.path(), arguments)
    }

    fn preview(&self) -> Result<serde_json::Value> {
        let output = self
            .command(&["import-preview", "--issue", "1", "--path", "main.rs"])?
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    fn import(&self, snapshot: &str) -> Result<Output> {
        self.command(&[
            "import",
            "--issue",
            "1",
            "--path",
            "main.rs",
            "--snapshot",
            snapshot,
        ])?
        .output()
        .map_err(Into::into)
    }

    fn signer(&self) -> Result<()> {
        let root = self.project.path();
        let key = self.home.path().join("signing-key");
        let output = platform::tool::Tool::SshKeygen
            .command()
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "fixture signing key generation failed"
        );
        let signers = self.home.path().join("allowed-signers");
        fs::write(
            &signers,
            format!(
                "fixture@example.com {}",
                fs::read_to_string(key.with_extension("pub"))?
            ),
        )?;
        let config = self.home.path().join(".gitconfig");
        git(
            root,
            &[
                "config",
                "--file",
                config.to_str().context("fixture config path")?,
                "gpg.ssh.allowedSignersFile",
                signers.to_str().context("fixture signers path")?,
            ],
        )?;
        for (name, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.com"),
            ("gpg.format", "ssh"),
            ("gpg.ssh.program", "ssh-keygen"),
            ("user.signingkey", key.to_str().context("fixture key path")?),
        ] {
            git(root, &["config", "--local", name, value])?;
        }
        Ok(())
    }

    /// An unborn project whose signed initial import lists `main.rs` and `lib.rs` for issue 1.
    fn imported_pair() -> Result<Self> {
        let fixture = Self::new()?;
        let root = fixture.project.path();
        fs::write(root.join("lib.rs"), "pub fn library() {}\n")?;
        git(root, &["add", "lib.rs"])?;
        fixture.signer()?;
        let scope = ["--issue", "1", "--path", "main.rs", "--path", "lib.rs"];
        let preview = fixture.command(&["import-preview"])?.args(scope).output()?;
        anyhow::ensure!(
            preview.status.success(),
            "{}",
            String::from_utf8_lossy(&preview.stderr)
        );
        let preview: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
        let imported = fixture
            .command(&["import"])?
            .args(scope)
            .args([
                "--snapshot",
                preview["snapshot"].as_str().context("snapshot")?,
            ])
            .output()?;
        anyhow::ensure!(
            imported.status.success(),
            "{}",
            String::from_utf8_lossy(&imported.stderr)
        );
        Ok(fixture)
    }

    fn select(&self, issue: &str, paths: &[&str]) -> Result<Output> {
        let mut command = self.command(&["select", "--issue", issue])?;
        for path in paths {
            command.args(["--path", path]);
        }
        Ok(command.output()?)
    }

    /// Saves the next state with the first selection's scopes `from` replaced by `to`, as an earlier release saved a narrowing that left dirty paths unselected.
    /// The new revision links to the old state bytes and has its history record, so `read` accepts it.
    fn narrow_legacy(&self, from: &str, to: &str) -> Result<()> {
        let state = self.state()?;
        let saved = fs::read(&state)?;
        let current: serde_json::Value = serde_json::from_slice(&saved)?;
        let revision = current["revision"].as_u64().context("revision")?;
        let text = std::str::from_utf8(&saved)?
            .strip_suffix('\n')
            .context("state newline")?;
        let link = format!(
            "\"revision\":{revision},\"previous\":{}",
            serde_json::to_string(&current["previous"])?
        );
        let from = format!("\"scopes\":{from}");
        anyhow::ensure!(
            text.contains(&link) && text.contains(&from),
            "unexpected state shape: {text}"
        );
        let narrowed = text
            .replacen(
                &link,
                &format!(
                    "\"revision\":{},\"previous\":\"{}\"",
                    revision + 1,
                    platform::build_inputs::hex(&Sha256::digest(&saved))
                ),
                1,
            )
            .replacen(&from, &format!("\"scopes\":{to}"), 1);
        fs::write(
            state.with_extension("history").join(format!(
                "{}.json",
                platform::build_inputs::hex(&Sha256::digest(narrowed.as_bytes()))
            )),
            format!("{narrowed}\n"),
        )?;
        fs::write(&state, format!("{narrowed}\n"))?;
        Ok(())
    }

    fn strand_library(&self) -> Result<()> {
        self.narrow_legacy(r#"["lib.rs","main.rs"]"#, r#"["main.rs"]"#)
    }

    /// An unborn project that imported `src`, added `src/later.rs` under that selection, and was then narrowed to `src/main.rs`.
    fn stranded_addition() -> Result<Self> {
        let fixture = Self::prepared()?;
        let root = fixture.project.path();
        fs::create_dir_all(root.join("src"))?;
        fs::write(root.join("src/main.rs"), "fn main() {}\n")?;
        git(root, &["add", "src/main.rs"])?;
        fixture.signer()?;
        let scope = ["--issue", "1", "--path", "src"];
        let preview = fixture.command(&["import-preview"])?.args(scope).output()?;
        anyhow::ensure!(
            preview.status.success(),
            "{}",
            String::from_utf8_lossy(&preview.stderr)
        );
        let preview: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
        let imported = fixture
            .command(&["import"])?
            .args(scope)
            .args([
                "--snapshot",
                preview["snapshot"].as_str().context("snapshot")?,
            ])
            .output()?;
        anyhow::ensure!(
            imported.status.success(),
            "{}",
            String::from_utf8_lossy(&imported.stderr)
        );
        fs::write(root.join("src/later.rs"), "pub fn later() {}\n")?;
        git(root, &["add", "src/later.rs"])?;
        fixture.narrow_legacy(r#"["src"]"#, r#"["src/main.rs"]"#)?;
        Ok(fixture)
    }

    /// Replaces `from` by `to` in the record of `revision` and relinks every later record and the state to the changed bytes.
    fn relink_history(&self, revision: u64, from: &str, to: &str) -> Result<()> {
        let mut records = std::collections::BTreeMap::new();
        for record in self.history()? {
            let bytes = fs::read(&record)?;
            let parsed: serde_json::Value = serde_json::from_slice(&bytes)?;
            records.insert(
                parsed["revision"].as_u64().context("revision")?,
                (record, bytes),
            );
        }
        let mut link = None;
        let mut latest = Vec::new();
        for (number, (record, bytes)) in records.range(revision..) {
            let text = std::str::from_utf8(bytes)?
                .strip_suffix('\n')
                .context("record newline")?;
            let changed = match &link {
                None => text.replacen(from, to, 1),
                Some((old, new)) => text.replacen(
                    &format!("\"previous\":\"{old}\""),
                    &format!("\"previous\":\"{new}\""),
                    1,
                ),
            };
            anyhow::ensure!(changed != text, "record {number} kept its bytes");
            latest = format!("{changed}\n").into_bytes();
            link = Some((
                platform::build_inputs::hex(&Sha256::digest(bytes)),
                platform::build_inputs::hex(&Sha256::digest(&latest)),
            ));
            fs::remove_file(record)?;
            fs::write(
                record.with_file_name(format!(
                    "{}.json",
                    platform::build_inputs::hex(&Sha256::digest(changed.as_bytes()))
                )),
                &latest,
            )?;
        }
        fs::write(self.state()?, latest)?;
        Ok(())
    }

    /// The history records of the local state, sorted by path.
    fn history(&self) -> Result<Vec<PathBuf>> {
        let mut records = fs::read_dir(self.state()?.with_extension("history"))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        records.sort();
        Ok(records)
    }

    fn state(&self) -> Result<PathBuf> {
        fs::read_dir(
            self.home
                .path()
                .join(".local/state/pr-workflow/local-issues"),
        )?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .context("initial import state missing")
    }
}

#[test]
fn an_initial_local_import_replaces_same_issue_unborn_selections() -> Result<()> {
    let fixture = InitialImportFixture::prepared()?;
    let root = fixture.project.path();
    let home = fixture.home.path();
    assert!(
        fixture
            .command(&[
                "select",
                "--issue",
                "1",
                "--path",
                "main.rs",
                "--path",
                "future.rs"
            ])?
            .output()?
            .status
            .success()
    );
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    fs::write(root.join(".editorconfig"), "root = true\n")?;
    git(root, &["add", "--all"])?;
    let scope = [
        "--issue",
        "1",
        "--path",
        "main.rs",
        "--path",
        ".editorconfig",
    ];
    let before = fs::read(fixture.state()?)?;
    let preview = fixture.command(&["import-preview"])?.args(scope).output()?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
    assert_eq!(
        preview["paths"],
        serde_json::json!([".editorconfig", "main.rs"])
    );
    assert_eq!(fs::read(fixture.state()?)?, before);
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from(".editorconfig")], home).is_err()
    );
    fixture.signer()?;
    let snapshot = preview["snapshot"].as_str().context("snapshot")?;
    let imported = fixture
        .command(&["import"])?
        .args(scope)
        .args(["--snapshot", snapshot])
        .output()?;
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    let state: serde_json::Value = serde_json::from_slice(&fs::read(fixture.state()?)?)?;
    assert_eq!(
        state["selections"].as_array().context("selections")?.len(),
        1
    );
    assert_eq!(
        state["selections"][0]["scopes"],
        serde_json::json!([".editorconfig", "main.rs"])
    );
    assert_eq!(state["imports"][0]["baseline"]["tree"], preview["tree"]);
    assert!(fixture.command(&["check"])?.output()?.status.success());
    platform::issue_context::guard_for(root, &[PathBuf::from(".editorconfig")], home)?;
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("future.rs")], home).is_err());
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    assert_eq!(git(root, &["for-each-ref", "--format=%(refname)"])?, "");
    assert!(
        !fixture
            .command(&["import"])?
            .args(scope)
            .args(["--snapshot", snapshot])
            .output()?
            .status
            .success()
    );
    assert!(!home.join("offline-gh.log").exists());
    Ok(())
}

#[test]
fn an_initial_local_import_refuses_selections_for_other_issues_or_branches() -> Result<()> {
    let fixture = InitialImportFixture::prepared()?;
    let root = fixture.project.path();
    let body = fixture.home.path().join("issue.md");
    assert!(
        fixture
            .command(&["create", "--title", "Preserve another scope", "--body-file"])?
            .arg(body)
            .output()?
            .status
            .success()
    );
    assert!(
        fixture
            .command(&["select", "--issue", "2", "--path", "main.rs"])?
            .output()?
            .status
            .success()
    );
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    git(root, &["add", "main.rs"])?;
    let before = fs::read(fixture.state()?)?;
    assert!(fixture.preview().is_err());
    assert!(!fixture.import("unreviewed")?.status.success());
    assert_eq!(fs::read(fixture.state()?)?, before);

    let fixture = InitialImportFixture::prepared()?;
    let root = fixture.project.path();
    assert!(
        fixture
            .command(&["select", "--issue", "1", "--path", "main.rs"])?
            .output()?
            .status
            .success()
    );
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    git(root, &["add", "main.rs"])?;
    let preview = fixture.preview()?;
    let snapshot = preview["snapshot"].as_str().context("snapshot")?;
    let before = fs::read(fixture.state()?)?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/other"])?;
    assert!(fixture.preview().is_err());
    assert!(!fixture.import(snapshot)?.status.success());
    assert_eq!(fs::read(fixture.state()?)?, before);
    Ok(())
}

#[test]
fn a_born_local_project_still_refuses_initial_import_and_late_selection() -> Result<()> {
    let fixture = InitialImportFixture::prepared()?;
    let root = fixture.project.path();
    assert!(
        fixture
            .command(&["select", "--issue", "1", "--path", "main.rs"])?
            .output()?
            .status
            .success()
    );
    fs::write(root.join("main.rs"), "fn main() {}\n")?;
    git(root, &["add", "main.rs"])?;
    fixture.signer()?;
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    fs::write(root.join(".editorconfig"), "root = true\n")?;
    git(root, &["add", ".editorconfig"])?;
    let scope = [
        "--issue",
        "1",
        "--path",
        "main.rs",
        "--path",
        ".editorconfig",
    ];
    let before = fs::read(fixture.state()?)?;
    let selected = fixture.command(&["select"])?.args(scope).output()?;
    assert!(!selected.status.success());
    assert!(String::from_utf8_lossy(&selected.stderr).contains("late local selection"));
    for action in ["import-preview", "import"] {
        let mut command = fixture.command(&[action])?;
        command.args(scope);
        if action == "import" {
            command.args(["--snapshot", "unreviewed"]);
        }
        let output = command.output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unborn: false"));
    }
    assert_eq!(fs::read(fixture.state()?)?, before);
    Ok(())
}

#[test]
fn an_initial_local_import_refuses_a_previously_committed_selection_without_refs() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    fixture.signer()?;
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    assert!(
        fixture
            .command(&["select", "--issue", "1", "--path", "main.rs"])?
            .output()?
            .status
            .success()
    );
    git(root, &["checkout", "--quiet", "--detach"])?;
    git(root, &["branch", "--delete", "main"])?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    let before = fs::read(fixture.state()?)?;
    assert!(fixture.preview().is_err());
    assert!(!fixture.import("unreviewed")?.status.success());
    assert_eq!(fs::read(fixture.state()?)?, before);
    Ok(())
}

#[test]
fn an_initial_local_import_attests_existing_artifacts_and_authorizes_only_future_scoped_work()
-> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    let home = fixture.home.path();
    fixture.signer()?;
    let preview = fixture.preview()?;
    let snapshot = preview["snapshot"].as_str().context("snapshot")?;
    let imported = fixture.import(snapshot)?;
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    assert!(String::from_utf8_lossy(&imported.stdout).contains("no earlier issue chronology"));
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    assert_eq!(git(root, &["for-each-ref"])?, "");
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home)?;
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("outside.rs")], home).is_err()
    );
    let state_path = fixture.state()?;
    let saved = fs::read(&state_path)?;
    let state: serde_json::Value = serde_json::from_slice(&saved)?;
    let baseline = &state["imports"][0]["baseline"];
    assert_eq!(baseline["tree"], preview["tree"]);
    assert_eq!(baseline["paths"], serde_json::json!(["main.rs"]));
    fs::write(
        root.join("main.rs"),
        "fn main() { println!(\"repaired after import\"); }\n",
    )?;
    assert!(fixture.command(&["check"])?.output()?.status.success());
    assert!(!fixture.import(snapshot)?.status.success());
    git(root, &["add", "main.rs"])?;
    git(
        root,
        &["commit", "--quiet", "-m", "fix: repair imported source"],
    )?;
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home)?;
    let observed: serde_json::Value = serde_json::from_slice(&fs::read(&state_path)?)?;
    assert_eq!(&observed["imports"][0]["baseline"], baseline);
    assert_eq!(observed["selections"][0]["source"]["kind"], "commit");
    assert_ne!(git(root, &["rev-parse", "HEAD^{tree}"])?, preview["tree"]);
    assert!(
        fixture
            .command(&["select", "--issue", "1", "--path", "future.rs"])?
            .output()?
            .status
            .success()
    );
    let reselected: serde_json::Value = serde_json::from_slice(&fs::read(&state_path)?)?;
    assert_eq!(&reselected["imports"][0]["baseline"], baseline);
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home).is_err());
    platform::issue_context::guard_for(root, &[PathBuf::from("future.rs")], home)?;
    assert!(
        fixture
            .command(&["status", "--issue", "1", "--state", "closed"])?
            .output()?
            .status
            .success()
    );
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], home).is_err());
    assert!(!home.join("offline-gh.log").exists());
    Ok(())
}

#[test]
fn an_initial_local_import_refuses_changed_previews_extras_history_and_identity_changes()
-> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    let first = fixture.preview()?;
    let snapshot = first["snapshot"].as_str().context("snapshot")?;
    let before = fs::read(fixture.state()?)?;
    fs::write(root.join("main.rs"), "fn main() { }\n")?;
    assert!(!fixture.import(snapshot)?.status.success());
    git(root, &["add", "main.rs"])?;
    assert!(!fixture.import(snapshot)?.status.success());
    fs::write(root.join("extra.rs"), "extra\n")?;
    assert!(fixture.preview().is_err());
    git(root, &["add", "extra.rs"])?;
    assert!(fixture.preview().is_err());
    git(root, &["rm", "--cached", "extra.rs"])?;
    fs::remove_file(root.join("extra.rs"))?;
    let current = fixture.preview()?;
    let current_snapshot = current["snapshot"].as_str().context("snapshot")?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/other"])?;
    assert!(!fixture.import(current_snapshot)?.status.success());
    git(root, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/project.git",
        ],
    )?;
    assert!(!fixture.import(current_snapshot)?.status.success());
    git(root, &["remote", "remove", "origin"])?;
    assert_eq!(fs::read(fixture.state()?)?, before);
    assert!(
        fixture
            .command(&["status", "--issue", "1", "--state", "closed"])?
            .output()?
            .status
            .success()
    );
    assert!(!fixture.import(current_snapshot)?.status.success());
    assert!(
        fixture
            .command(&["status", "--issue", "1", "--state", "open"])?
            .output()?
            .status
            .success()
    );
    fixture.signer()?;
    git(root, &["commit", "--quiet", "-m", "feat: existing history"])?;
    assert!(fixture.preview().is_err());
    assert!(!fixture.import(current_snapshot)?.status.success());
    Ok(())
}

#[test]
fn an_initial_local_import_refuses_project_controlled_signers() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    let preview = fixture.preview()?;
    let snapshot = preview["snapshot"].as_str().context("snapshot")?;
    let before = fs::read(fixture.state()?)?;
    assert!(!fixture.import(snapshot)?.status.success());
    assert_eq!(fs::read(fixture.state()?)?, before);
    fixture.signer()?;
    let attacker_key = fixture.home.path().join("attacker-signing-key");
    let generated = platform::tool::Tool::SshKeygen
        .command()
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&attacker_key)
        .output()?;
    assert!(generated.status.success());
    let attacker_signers = fixture.home.path().join("attacker-signers");
    fs::write(
        &attacker_signers,
        format!(
            "fixture@example.com {}",
            fs::read_to_string(attacker_key.with_extension("pub"))?
        ),
    )?;
    git(
        root,
        &[
            "config",
            "--local",
            "user.signingkey",
            attacker_key.to_str().context("attacker key path")?,
        ],
    )?;
    git(
        root,
        &[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            attacker_signers.to_str().context("attacker signers path")?,
        ],
    )?;
    assert!(!fixture.import(snapshot)?.status.success());
    assert_eq!(fs::read(fixture.state()?)?, before);
    git(
        root,
        &[
            "config",
            "--local",
            "user.signingkey",
            fixture
                .home
                .path()
                .join("signing-key")
                .to_str()
                .context("owner key path")?,
        ],
    )?;
    let imported = fixture.import(snapshot)?;
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], fixture.home.path())?;
    Ok(())
}

#[test]
fn an_initial_local_import_rejects_signed_baseline_tampering_and_global_key_revocation()
-> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    fixture.signer()?;
    let preview = fixture.preview()?;
    let imported = fixture.import(preview["snapshot"].as_str().context("snapshot")?)?;
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    let state_path = fixture.state()?;
    let saved = fs::read(&state_path)?;
    let mut state: serde_json::Value = serde_json::from_slice(&saved)?;
    state["imports"][0]["baseline"]["tree"] = serde_json::json!("a".repeat(40));
    let mut forged = serde_json::to_vec(&state)?;
    let record = state_path.with_extension("history").join(format!(
        "{}.json",
        platform::build_inputs::hex(&Sha256::digest(&forged))
    ));
    forged.push(b'\n');
    fs::write(record, &forged)?;
    fs::write(&state_path, &forged)?;
    let error =
        platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], fixture.home.path())
            .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("signed initial import baseline differs"),
        "{error:#}"
    );
    fs::write(&state_path, saved)?;
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], fixture.home.path())?;
    let untrusted = fixture.home.path().join("sibling-project-signers");
    fs::write(
        &untrusted,
        fs::read(fixture.home.path().join("allowed-signers"))?,
    )?;
    git(
        root,
        &[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            untrusted.to_str().context("signer path")?,
        ],
    )?;
    platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], fixture.home.path())?;
    fs::write(
        fixture.home.path().join("allowed-signers"),
        "untrusted@example.com ssh-ed25519 invalid\n",
    )?;
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("main.rs")], fixture.home.path())
            .is_err()
    );
    Ok(())
}

#[test]
fn an_initial_local_import_refuses_an_alternate_or_hidden_index() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    let index = fixture.home.path().join("alternate-index");
    fs::copy(root.join(".git/index"), &index)?;
    let preview = fixture
        .command(&["import-preview", "--issue", "1", "--path", "main.rs"])?
        .env("GIT_INDEX_FILE", index)
        .output()?;
    assert!(!preview.status.success());
    assert!(String::from_utf8_lossy(&preview.stderr).contains("alternate Git index"));
    git(root, &["update-index", "--assume-unchanged", "main.rs"])?;
    fs::write(root.join("main.rs"), "changed but hidden\n")?;
    assert!(fixture.preview().is_err());
    git(root, &["update-index", "--no-assume-unchanged", "main.rs"])?;
    git(root, &["add", "main.rs"])?;
    git(root, &["update-index", "--skip-worktree", "main.rs"])?;
    assert!(fixture.preview().is_err());
    Ok(())
}

#[test]
fn initial_import_ignores_only_selections_whose_source_commits_no_longer_exist() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    commit_first_local_source(root)?;
    let head = git(root, &["rev-parse", "HEAD"])?;
    let branch = git(root, &["symbolic-ref", "HEAD"])?;
    let selected = fixture
        .command(&["select", "--issue", "1", "--path", "main.rs"])?
        .output()?;
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    let native = PathBuf::from(git(root, &["--exec-path"])?)
        .join(format!("git{}", std::env::consts::EXE_SUFFIX));
    let remove = |arguments: &[&str]| -> Result<()> {
        let output = fixture_git::command(&native, &root.join("gitconfig"))
            .current_dir(root)
            .args(arguments)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "fixture removal: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    remove(&["update-ref", "-d", &branch])?;
    assert!(
        fixture.preview().is_err(),
        "an existing dangling commit still binds its selection"
    );
    remove(&["reflog", "expire", "--expire=now", "--all"])?;
    remove(&["prune", "--expire=now"])?;
    assert!(git(root, &["cat-file", "-e", &head]).is_err());
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let preview = fixture.preview()?;
    assert_eq!(
        fs::read(&state)?,
        before,
        "preview must leave history unchanged"
    );
    fixture.signer()?;
    let imported = fixture.import(preview["snapshot"].as_str().context("snapshot")?)?;
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    assert!(
        fixture.preview().is_err(),
        "an earlier signed import still prevents another import"
    );
    let stored: serde_json::Value = serde_json::from_slice(&fs::read(state)?)?;
    assert_eq!(stored["selections"][0]["source"]["kind"], "unborn");
    assert_eq!(
        stored["selections"].as_array().context("selections")?.len(),
        1
    );
    Ok(())
}

#[test]
fn a_local_selection_recovers_paths_that_a_legacy_narrowing_stranded() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    let home = fixture.home.path();
    fs::write(
        root.join("main.rs"),
        "fn main() { println!(\"changed after import\"); }\n",
    )?;
    git(root, &["add", "main.rs"])?;
    fixture.strand_library()?;
    let stranded = fixture.command(&["check"])?.output()?;
    assert!(!stranded.status.success());
    assert!(
        String::from_utf8_lossy(&stranded.stderr)
            .contains("path lib.rs lacks a selected open local issue"),
        "{}",
        String::from_utf8_lossy(&stranded.stderr)
    );
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let uncovered = fixture.select("1", &["main.rs"])?;
    assert!(!uncovered.status.success());
    let cause = refusal(&uncovered)["cause"]
        .as_str()
        .context("refusal cause")?
        .to_owned();
    assert!(
        cause.contains("lib.rs") && cause.contains("--path"),
        "{cause}"
    );
    assert_eq!(fs::read(&state)?, before);
    let recovered = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let checked = fixture.command(&["check"])?.output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    platform::issue_context::guard_for(root, &[PathBuf::from("lib.rs")], home)?;
    let state: serde_json::Value = serde_json::from_slice(&fs::read(fixture.state()?)?)?;
    assert_ne!(
        state["imports"][0]["baseline"]["tree"],
        git(root, &["write-tree"])?
    );
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    Ok(())
}

#[test]
fn a_local_selection_refuses_a_narrowing_that_strands_dirty_paths() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let narrowed = fixture.select("1", &["main.rs"])?;
    assert!(!narrowed.status.success());
    let cause = refusal(&narrowed)["cause"]
        .as_str()
        .context("refusal cause")?
        .to_owned();
    assert!(
        cause.contains("lib.rs") && cause.contains("--path") && !cause.contains("main.rs"),
        "{cause}"
    );
    assert_eq!(fs::read(&state)?, before);
    assert!(fixture.command(&["check"])?.output()?.status.success());
    let repeated = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(
        repeated.status.success(),
        "{}",
        String::from_utf8_lossy(&repeated.stderr)
    );
    let broadened = fixture.select("1", &["main.rs", "lib.rs", "future.rs"])?;
    assert!(
        broadened.status.success(),
        "{}",
        String::from_utf8_lossy(&broadened.stderr)
    );
    Ok(())
}

#[test]
fn a_local_selection_still_refuses_dirty_paths_that_no_earlier_selection_held() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    fixture.strand_library()?;
    let body = fixture.home.path().join("issue.md");
    assert!(
        fixture
            .command(&["create", "--title", "Preserve another scope", "--body-file"])?
            .arg(body)
            .output()?
            .status
            .success()
    );
    fs::write(root.join("later.rs"), "pub fn later() {}\n")?;
    git(root, &["add", "later.rs"])?;
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let late = fixture.select("1", &["main.rs", "lib.rs", "later.rs"])?;
    assert!(!late.status.success());
    assert!(
        String::from_utf8_lossy(&late.stderr).contains("unregistered dirty path later.rs"),
        "{}",
        String::from_utf8_lossy(&late.stderr)
    );
    git(root, &["rm", "--cached", "--quiet", "later.rs"])?;
    fs::remove_file(root.join("later.rs"))?;
    let other_issue = fixture.select("2", &["main.rs", "lib.rs"])?;
    assert!(!other_issue.status.success());
    assert!(
        String::from_utf8_lossy(&other_issue.stderr).contains("unregistered dirty path lib.rs"),
        "{}",
        String::from_utf8_lossy(&other_issue.stderr)
    );
    git(root, &["symbolic-ref", "HEAD", "refs/heads/other"])?;
    let other_branch = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(!other_branch.status.success());
    assert!(
        String::from_utf8_lossy(&other_branch.stderr).contains("unregistered dirty path"),
        "{}",
        String::from_utf8_lossy(&other_branch.stderr)
    );
    git(root, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    assert_eq!(fs::read(&state)?, before);
    Ok(())
}

#[test]
fn a_local_selection_stops_recovering_unborn_selections_after_the_first_commit() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    let narrowed = fixture.select("1", &["main.rs"])?;
    assert!(
        narrowed.status.success(),
        "{}",
        String::from_utf8_lossy(&narrowed.stderr)
    );
    fs::write(root.join("lib.rs"), "pub fn library() { /* repaired */ }\n")?;
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let late = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(!late.status.success());
    assert!(
        String::from_utf8_lossy(&late.stderr).contains("unregistered dirty path lib.rs"),
        "{}",
        String::from_utf8_lossy(&late.stderr)
    );
    assert_eq!(fs::read(&state)?, before);
    assert!(!fixture.command(&["check"])?.output()?.status.success());
    git(root, &["checkout", "--quiet", "--detach"])?;
    git(root, &["branch", "--delete", "main"])?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    assert_eq!(
        platform::local_issues::source(root)?,
        platform::local_issues::Source::Unborn
    );
    let reborn = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(!reborn.status.success());
    assert!(
        String::from_utf8_lossy(&reborn.stderr).contains("unregistered dirty path lib.rs"),
        "{}",
        String::from_utf8_lossy(&reborn.stderr)
    );
    assert_eq!(fs::read(&state)?, before);
    Ok(())
}

#[test]
fn a_local_reselection_behind_a_stale_selection_names_the_stale_source() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    let first = git(root, &["rev-parse", "HEAD"])?;
    assert!(fixture.command(&["check"])?.output()?.status.success());
    let body = fixture.home.path().join("issue.md");
    assert!(
        fixture
            .command(&["create", "--title", "Repair library", "--body-file"])?
            .arg(&body)
            .output()?
            .status
            .success()
    );
    fs::write(root.join("main.rs"), "fn main() { /* later */ }\n")?;
    git(
        root,
        &["commit", "--quiet", "--all", "-m", "feat: move ahead"],
    )?;
    let later = fixture.select("2", &["lib.rs"])?;
    assert!(
        later.status.success(),
        "{}",
        String::from_utf8_lossy(&later.stderr)
    );
    git(root, &["reset", "--quiet", "--hard", first.trim()])?;
    fs::write(root.join("lib.rs"), "pub fn library() { /* repaired */ }\n")?;
    fs::write(root.join("main.rs"), "fn main() { /* repaired */ }\n")?;
    let before = fs::read(fixture.state()?)?;
    let narrowed = fixture.select("1", &["lib.rs"])?;
    let refusal = String::from_utf8_lossy(&narrowed.stderr);
    assert!(!narrowed.status.success());
    assert!(
        refusal.contains("an earlier selection of dirty path lib.rs is no longer current"),
        "{refusal}"
    );
    assert!(
        refusal.contains("main.rs; include them in --path"),
        "{refusal}"
    );
    assert_eq!(fs::read(fixture.state()?)?, before);
    let reselected = fixture.select("1", &["main.rs", "lib.rs"])?;
    let refusal = String::from_utf8_lossy(&reselected.stderr);
    assert!(!reselected.status.success());
    assert!(refusal.contains("an earlier selection of dirty path lib.rs is no longer current"));
    assert!(refusal.contains("is not an ancestor"), "{refusal}");
    assert!(!refusal.contains("include them in --path"), "{refusal}");
    assert_eq!(fs::read(fixture.state()?)?, before);
    let checked = fixture.command(&["check"])?.output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    Ok(())
}

#[test]
fn a_rolled_back_reselection_leaves_another_valid_selection_in_force() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    let first = git(root, &["rev-parse", "HEAD"])?;
    assert!(fixture.command(&["check"])?.output()?.status.success());
    let body = fixture.home.path().join("issue.md");
    assert!(
        fixture
            .command(&["create", "--title", "Repair library", "--body-file"])?
            .arg(&body)
            .output()?
            .status
            .success()
    );
    let other = fixture.select("2", &["lib.rs"])?;
    assert!(
        other.status.success(),
        "{}",
        String::from_utf8_lossy(&other.stderr)
    );
    fs::write(root.join("main.rs"), "fn main() { /* later */ }\n")?;
    git(
        root,
        &["commit", "--quiet", "--all", "-m", "feat: move ahead"],
    )?;
    let refreshed = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(
        refreshed.status.success(),
        "{}",
        String::from_utf8_lossy(&refreshed.stderr)
    );
    git(root, &["reset", "--quiet", "--hard", first.trim()])?;
    fs::write(root.join("lib.rs"), "pub fn library() { /* repaired */ }\n")?;
    let checked = fixture.command(&["check"])?.output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn local_selection_recovery_ignores_unreadable_records_outside_the_chain() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let fixture = InitialImportFixture::stranded_addition()?;
    let stray = fixture
        .state()?
        .with_extension("history")
        .join("stray.json");
    fs::write(&stray, "{}\n")?;
    fs::set_permissions(&stray, fs::Permissions::from_mode(0o000))?;
    if fs::read(&stray).is_ok() {
        return Ok(());
    }
    let recovered = fixture.select("1", &["src"])?;
    fs::set_permissions(&stray, fs::Permissions::from_mode(0o600))?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    Ok(())
}

#[test]
fn a_full_local_selection_recovers_paths_added_under_an_earlier_selection() -> Result<()> {
    let fixture = InitialImportFixture::stranded_addition()?;
    let root = fixture.project.path();
    let home = fixture.home.path();
    let stranded = fixture.command(&["check"])?.output()?;
    assert!(
        String::from_utf8_lossy(&stranded.stderr)
            .contains("path src/later.rs lacks a selected open local issue"),
        "{}",
        String::from_utf8_lossy(&stranded.stderr)
    );
    let staged = git(root, &["diff", "--cached", "--name-only"])?;
    assert!(
        fixture
            .command(&["status", "--issue", "1", "--state", "closed"])?
            .output()?
            .status
            .success()
    );
    assert!(!fixture.select("1", &["src"])?.status.success());
    assert!(
        fixture
            .command(&["status", "--issue", "1", "--state", "open"])?
            .output()?
            .status
            .success()
    );
    let recovered = fixture.select("1", &["src"])?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let checked = fixture.command(&["check"])?.output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    platform::issue_context::guard_for(root, &[PathBuf::from("src/later.rs")], home)?;
    assert_eq!(git(root, &["diff", "--cached", "--name-only"])?, staged);
    Ok(())
}

#[test]
fn local_selection_recovery_refuses_unverifiable_or_unchained_history() -> Result<()> {
    let fixture = InitialImportFixture::stranded_addition()?;
    let root = fixture.project.path();
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let forged = {
        let mut current: serde_json::Value = serde_json::from_slice(&before)?;
        current["selections"][0]["scopes"] = serde_json::json!(["extra.rs", "src"]);
        serde_json::to_vec(&current)?
    };
    let unchained = state.with_extension("history").join(format!(
        "{}.json",
        platform::build_inputs::hex(&Sha256::digest(&forged))
    ));
    fs::write(&unchained, [forged.as_slice(), b"\n"].concat())?;
    fs::write(root.join("extra.rs"), "pub fn extra() {}\n")?;
    git(root, &["add", "extra.rs"])?;
    let adopted = fixture.select("1", &["src", "extra.rs"])?;
    assert!(!adopted.status.success());
    assert!(
        String::from_utf8_lossy(&adopted.stderr).contains("unregistered dirty path extra.rs"),
        "{}",
        String::from_utf8_lossy(&adopted.stderr)
    );
    git(root, &["rm", "--cached", "--quiet", "extra.rs"])?;
    fs::remove_file(root.join("extra.rs"))?;
    fs::remove_file(unchained)?;
    let current: serde_json::Value = serde_json::from_slice(&before)?;
    let latest = current["revision"].as_u64().context("revision")?;
    let mut earlier = 0;
    for record in fixture.history()? {
        let original = fs::read(&record)?;
        let revision: serde_json::Value = serde_json::from_slice(&original)?;
        if revision["revision"].as_u64() == Some(latest) {
            continue;
        }
        earlier += 1;
        fs::write(&record, [original.as_slice(), b" "].concat())?;
        let altered = fixture.select("1", &["src"])?;
        fs::remove_file(&record)?;
        let missing = fixture.select("1", &["src"])?;
        fs::write(&record, &original)?;
        for refused in [altered, missing] {
            assert!(!refused.status.success(), "{record:?}");
            assert!(
                String::from_utf8_lossy(&refused.stderr).contains("local issue history"),
                "{}",
                String::from_utf8_lossy(&refused.stderr)
            );
        }
        assert_eq!(fs::read(&state)?, before);
    }
    assert_eq!(earlier, latest - 1);
    let snapshot = fixture
        .history()?
        .into_iter()
        .map(|record| Ok((fs::read(&record)?, record)))
        .collect::<Result<Vec<_>>>()?;
    let checkout = current["checkout"].as_str().context("checkout")?;
    fixture.relink_history(
        latest - 1,
        &format!("\"checkout\":{}", serde_json::to_string(checkout)?),
        &format!(
            "\"checkout\":{}",
            serde_json::to_string(&format!("{checkout}-elsewhere"))?
        ),
    )?;
    assert!(fixture.command(&["status"])?.output()?.status.success());
    let unrelated = fixture.select("1", &["src"])?;
    assert!(!unrelated.status.success());
    assert!(
        String::from_utf8_lossy(&unrelated.stderr).contains(&format!(
            "local issue history revision {} belongs to another state",
            latest - 1
        )),
        "{}",
        String::from_utf8_lossy(&unrelated.stderr)
    );
    for record in fixture.history()? {
        fs::remove_file(record)?;
    }
    for (bytes, record) in snapshot {
        fs::write(record, bytes)?;
    }
    fs::write(&state, &before)?;
    let recovered = fixture.select("1", &["src"])?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    Ok(())
}

#[test]
fn a_local_selection_recovers_a_committed_selection_from_history() -> Result<()> {
    let fixture = InitialImportFixture::imported_pair()?;
    let root = fixture.project.path();
    git(root, &["commit", "--quiet", "-m", "feat: preserve source"])?;
    assert!(fixture.command(&["check"])?.output()?.status.success());
    let narrowed = fixture.select("1", &["main.rs"])?;
    assert!(
        narrowed.status.success(),
        "{}",
        String::from_utf8_lossy(&narrowed.stderr)
    );
    fs::write(root.join("lib.rs"), "pub fn library() { /* repaired */ }\n")?;
    assert!(!fixture.command(&["check"])?.output()?.status.success());
    let head = git(root, &["rev-parse", "HEAD"])?;
    git(root, &["checkout", "--quiet", "--detach"])?;
    git(root, &["branch", "--delete", "main"])?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    let state = fixture.state()?;
    let before = fs::read(&state)?;
    let detached = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(!detached.status.success());
    assert!(
        String::from_utf8_lossy(&detached.stderr).contains("unregistered dirty path"),
        "{}",
        String::from_utf8_lossy(&detached.stderr)
    );
    assert_eq!(fs::read(&state)?, before);
    git(root, &["update-ref", "refs/heads/main", head.trim()])?;
    let recovered = fixture.select("1", &["main.rs", "lib.rs"])?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    assert!(fixture.command(&["check"])?.output()?.status.success());
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_initial_local_import_refuses_paths_whose_normalization_changes_identity() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    fs::write(root.join("src\\outside.rs"), "outside\n")?;
    git(root, &["add", "src\\outside.rs"])?;
    let preview = fixture
        .command(&[
            "import-preview",
            "--issue",
            "1",
            "--path",
            "main.rs",
            "--path",
            "src",
        ])?
        .output()?;
    assert!(!preview.status.success());
    assert!(String::from_utf8_lossy(&preview.stderr).contains("changes identity"));
    Ok(())
}

#[test]
fn local_issues_keep_separate_scopes_and_refuse_closed_stale_or_late_work() -> Result<()> {
    let fixture = Fixture::new("Preserve local inputs.\n")?;
    let root = fixture.directory.path();
    let home = fixture.context_home.path();
    git(root, &["remote", "remove", "origin"])?;
    assert!(
        local_command(root, home, &["init"])?
            .output()?
            .status
            .success()
    );
    for title in ["Keep first input", "Keep second input"] {
        let created = local_command(root, home, &["create", "--title", title, "--body-file"])?
            .arg(&fixture.body)
            .output()?;
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
    }
    for (issue, path) in [("1", "first.rs"), ("2", "second.rs")] {
        assert!(
            local_command(root, home, &["select", "--issue", issue, "--path", path])?
                .output()?
                .status
                .success()
        );
    }
    platform::issue_context::guard_for(
        root,
        &[PathBuf::from("first.rs"), PathBuf::from("second.rs")],
        home,
    )?;
    let closed =
        local_command(root, home, &["status", "--issue", "1", "--state", "closed"])?.output()?;
    assert!(closed.status.success());
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("first.rs")], home).is_err());
    platform::issue_context::guard_for(root, &[PathBuf::from("second.rs")], home)?;
    fs::create_dir_all(root.join(".pr-workflow"))?;
    fs::write(root.join(LEGACY_TRANSPORT), r#"{"schema":1,"receipts":[]}"#)?;
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("forged.rs")], home).is_err());
    fs::remove_dir_all(root.join(".pr-workflow"))?;
    fs::write(root.join("late.rs"), "fn late() {}\n")?;
    let late =
        local_command(root, home, &["select", "--issue", "2", "--path", "late.rs"])?.output()?;
    assert!(!late.status.success());
    assert!(String::from_utf8_lossy(&late.stderr).contains("late local selection"));
    fs::remove_file(root.join("late.rs"))?;
    let branch = git(root, &["symbolic-ref", "--short", "HEAD"])?;
    let unrelated = git(
        root,
        &[
            "commit-tree",
            "HEAD^{tree}",
            "-m",
            "unrelated fixture source",
        ],
    )?;
    git(
        root,
        &["update-ref", &format!("refs/heads/{branch}"), &unrelated],
    )?;
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("second.rs")], home).is_err());
    git(
        root,
        &["update-ref", &format!("refs/heads/{branch}"), &fixture.head],
    )?;
    let state = fs::read_dir(home.join(".local/state/pr-workflow/local-issues"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .context("owned local issue state missing")?;
    let original = fs::read(&state)?;
    let mut tampered: serde_json::Value = serde_json::from_slice(&original)?;
    tampered["issues"]["1"]["status"] = serde_json::json!("open");
    fs::write(&state, serde_json::to_vec(&tampered)?)?;
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("first.rs")], home).is_err());
    fs::write(state, original)?;
    git(root, &["branch", "other"])?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/other"])?;
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("second.rs")], home).is_err());
    assert!(!home.join("offline-gh.log").exists());
    Ok(())
}

#[test]
fn local_selection_names_missing_ignore_files_before_generated_paths() -> Result<()> {
    let fixture = Fixture::new("Preserve effective project ignore rules.\n")?;
    let root = fixture.directory.path();
    let home = fixture.context_home.path();
    git(root, &["remote", "remove", "origin"])?;
    let ignore = "node_modules/\n.cloudflare/\n";
    fs::write(root.join(".gitignore"), ignore)?;
    git(root, &["add", ".gitignore"])?;
    git(
        root,
        &["commit", "--quiet", "-m", "Ignore generated artifacts"],
    )?;
    assert!(
        local_command(root, home, &["init"])?
            .output()?
            .status
            .success()
    );
    let created = local_command(
        root,
        home,
        &["create", "--title", "Preserve ignore rules", "--body-file"],
    )?
    .arg(&fixture.body)
    .output()?;
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(
        local_command(
            root,
            home,
            &["select", "--issue", "1", "--path", ".gitignore"]
        )?
        .output()?
        .status
        .success()
    );
    for directory in ["node_modules/package", ".cloudflare/state"] {
        fs::create_dir_all(root.join(directory))?;
        fs::write(root.join(directory).join("generated.json"), "{}\n")?;
    }
    let selected = local_command(
        root,
        home,
        &[
            "select",
            "--issue",
            "1",
            "--path",
            ".gitignore",
            "--path",
            "main.rs",
        ],
    )?
    .output()?;
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    fs::remove_file(root.join(".gitignore"))?;
    for staged in [false, true] {
        if staged {
            git(root, &["add", "-u"])?;
        }
        let refused = local_command(root, home, &["select", "--issue", "1", "--path", "main.rs"])?
            .output()?;
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success());
        assert!(
            stderr.contains("missing ignore file .gitignore"),
            "{stderr}"
        );
        assert!(!stderr.contains("generated.json"), "{stderr}");
    }
    Ok(())
}

#[test]
fn local_selection_detects_a_missing_indexed_ignore_file_without_a_head() -> Result<()> {
    let fixture = InitialImportFixture::new()?;
    let root = fixture.project.path();
    fs::write(root.join(".gitignore"), "node_modules/\n")?;
    git(root, &["add", ".gitignore"])?;
    fs::remove_file(root.join(".gitignore"))?;
    fs::create_dir_all(root.join("node_modules/package"))?;
    fs::write(root.join("node_modules/package/generated.json"), "{}\n")?;
    let refused = fixture
        .command(&["select", "--issue", "1", "--path", "main.rs"])?
        .output()?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("missing ignore file .gitignore"),
        "{stderr}"
    );
    assert!(!stderr.contains("generated.json"), "{stderr}");
    Ok(())
}

#[test]
fn remote_promotion_requires_checked_start_and_preserves_actual_local_history() -> Result<()> {
    let fixture = Fixture::new("Preserve local inputs.\n")?;
    let root = fixture.directory.path();
    let home = fixture.context_home.path();
    git(root, &["remote", "remove", "origin"])?;
    assert!(
        local_command(root, home, &["init"])?
            .output()?
            .status
            .success()
    );
    let created = local_command(
        root,
        home,
        &["create", "--title", "Keep local inputs", "--body-file"],
    )?
    .arg(&fixture.body)
    .output()?;
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(
        local_command(root, home, &["select", "--issue", "1", "--path", "body.md"])?
            .output()?
            .status
            .success()
    );
    fs::write(&fixture.body, format!("{BODY}\nCloses #23.\n"))?;
    let publication = fixture
        .personal_command("create")?
        .args([
            "--issue",
            "23",
            "--title",
            "fix: preserve inputs",
            "--head",
            "feature",
            "--body-file",
        ])
        .arg(&fixture.body)
        .env("GH_FIXTURE_FAILURE", "user")
        .output()?;
    assert!(!publication.status.success());
    assert_eq!(refusal(&publication)["rule"], "pr.auth");
    assert!(!fixture.log()?.contains("\ncreate\n"));
    fs::write(
        &fixture.body,
        "Changed previously registered local input.\n",
    )?;
    fs::write(
        root.join("body.md"),
        "Changed previously registered local input.\n",
    )?;
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/34dipity/project.git",
        ],
    )?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("body.md")], home).is_err());
    let late_remote = start.output()?;
    assert!(!late_remote.status.success());
    assert!(
        String::from_utf8_lossy(&late_remote.stderr).contains("lacks an earlier checked context")
    );
    let promoted = start.arg("--promote-local").output()?;
    assert!(
        promoted.status.success(),
        "{}",
        String::from_utf8_lossy(&promoted.stderr)
    );
    assert!(
        String::from_utf8_lossy(&promoted.stdout)
            .contains("remote authorization begins at this checked start")
    );
    platform::issue_context::guard_for(root, &[PathBuf::from("body.md")], home)?;
    let manifest = platform::issue_context::local_for(root, home)?;
    assert_eq!(manifest.receipts.len(), 1);
    assert_eq!(manifest.receipts[0].context.issue, Some(23));
    assert!(!manifest.receipts[0].context.adopted);
    assert!(home.join(".local/state/pr-workflow/local-issues").exists());
    let local_check = local_command(root, home, &["check"])?.output()?;
    assert!(!local_check.status.success());
    Ok(())
}

#[test]
fn readying_refuses_a_closed_published_or_failing_pr() -> Result<()> {
    for (state, draft) in [("CLOSED", true), ("OPEN", false)] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":state,"isDraft":draft});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?;
        assert_eq!(rule(&output), "pr.state");
    }
    let fixture = Fixture::new(BODY)?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true,
        "statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"}]});
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .output()?;
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.checks");
    assert_eq!(record["next"], "gh pr checks 17 --repo owner/project");
    Ok(())
}

#[test]
fn ready_accepts_a_head_without_reported_or_required_checks() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let view = serde_json::json!({
        "title": "fix: preserve edits", "body": BODY,
        "state": "OPEN", "isDraft": true, "statusCheckRollup": []
    });
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .env(
            "GH_FIXTURE_WORKFLOWS",
            r#"{"data":{"repository":{"object":null}}}"#,
        )
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("\nready\n"));
    Ok(())
}

#[test]
fn an_unusable_repository_policy_or_identity_is_refused_by_its_rule() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = fixture.command_for_repo("start", "owner")?.output()?;
    assert_eq!(rule(&output), "pr.repository");
    let output = fixture
        .command("start")?
        .args(["--title-policy", "missing.json"])
        .output()?;
    assert_eq!(rule(&output), "pr.title-policy");
    let output = fixture
        .command("start")?
        .env("GH_FIXTURE_USER", r#"{"login":"34dipity","id":0}"#)
        .output()?;
    assert_eq!(rule(&output), "pr.auth");
    let output = fixture
        .personal_command("start")?
        .env(
            "GH_FIXTURE_REPOSITORY",
            serde_json::json!({
                "full_name":"34dipity/project","owner":{"login":"34dipity","id":1},"fork":false
            })
            .to_string(),
        )
        .output()?;
    assert_eq!(rule(&output), "pr.policy");
    Ok(())
}

#[test]
fn creation_refuses_an_invalid_branch_and_reports_a_failed_request() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = fixture
        .command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "a b"])
        .output()?;
    assert_eq!(rule(&output), "pr.branch");
    let output = fixture
        .command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature"])
        .env("GH_FIXTURE_FAILURE", "create")
        .output()?;
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.failed");
    assert_eq!(record["next"], "pr-workflow create --help");
    Ok(())
}

/// The checkout file where an earlier release wrote issue contexts, which grants no authority.
const LEGACY_TRANSPORT: &str = ".pr-workflow/contexts.json";

/// A described diagram that the personal fixture repository stores, which a personal body shows.
const DIAGRAM: &str = "![Flow of the preserved edits](https://github.com/34dipity/project/blob/diagrams/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.svg?raw=true)";
const BODY: &str = "## Why\nAvoid losing edits.\n\n![Flow of the preserved edits](https://github.com/34dipity/project/blob/diagrams/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.svg?raw=true)\n\n## Changes\nPreserve the original input.\n\n## Validation\nThe targeted regression test passed.\n";

/// Whether the command names `--issue 23`, the issue GitHub returns, what follows [`BODY`] in the document, and whether publication proceeds.
type Publication = (bool, Option<&'static str>, &'static str, bool);

const PUBLICATIONS: &[Publication] = &[
    (false, None, "\nCloses #23.\n", false),
    (true, None, "", false),
    (true, None, "\n<!-- Closes #23. -->\n", false),
    (true, None, "\n`Closes #23.`\n", false),
    (true, None, "\n```text\nCloses #23.\n```\n", false),
    (true, None, "\nCloses #230.\n", false),
    (
        true,
        None,
        "\n- Not run: the stopped engine.\n\nCloses #23.\n",
        true,
    ),
    (
        true,
        None,
        "\n| Check | Result |\n| --- | --- |\n| proofs | passed |\n\nCloses #23.\n",
        true,
    ),
    (
        true,
        None,
        "\nCloses https://github.com/other/project/issues/23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":"Input must survive.","state":"closed","html_url":"https://github.com/34dipity/project/issues/23"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":24,"title":"Preserve edits","body":"Input must survive.","state":"open","html_url":"https://github.com/34dipity/project/issues/24"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":null,"state":"open","html_url":"https://github.com/34dipity/project/issues/23"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":"<!-- instructions -->","state":"open","html_url":"https://github.com/34dipity/project/issues/23"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":"TODO: describe intent","state":"open","html_url":"https://github.com/34dipity/project/issues/23"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":"Input must survive.","state":"open","html_url":"https://github.com/other/project/issues/23"}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (
        true,
        Some(
            r#"{"number":23,"title":"Preserve edits","body":"Input must survive.","state":"open","html_url":"https://github.com/34dipity/project/issues/23","pull_request":{}}"#,
        ),
        "\nCloses #23.\n",
        false,
    ),
    (true, Some("{truncated"), "\nCloses #23.\n", false),
    (true, None, "\nCloses #23.\n", true),
    (
        true,
        None,
        "\nFixes [the issue](https://github.com/34dipity/project/issues/23).\n",
        true,
    ),
];

#[test]
fn personal_publication_requires_a_real_open_issue_and_visible_reference() -> Result<()> {
    for operation in ["create", "edit", "ready"] {
        for &(issue_argument, issue, suffix, accepted) in PUBLICATIONS {
            let body = format!("{BODY}{suffix}");
            let fixture = Fixture::new(&body)?;
            let mut command = fixture.personal_command(operation)?;
            if operation == "ready" {
                command.args(["--pr", "17"]).env(
                    "GH_FIXTURE_VIEW",
                    serde_json::json!({
                        "title":"fix: preserve edits","body":body,"state":"OPEN","isDraft":true
                    })
                    .to_string(),
                );
            } else {
                command
                    .args(["--title", "fix: preserve edits", "--body-file"])
                    .arg(&fixture.body);
                command.args(if operation == "create" {
                    ["--head", "feature"]
                } else {
                    ["--pr", "17"]
                });
            }
            if issue_argument {
                command.args(["--issue", "23"]);
            }
            if let Some(issue) = issue {
                command.env("GH_FIXTURE_ISSUE", issue);
            }
            let output = command.output()?;
            assert_eq!(
                output.status.success(),
                accepted,
                "{operation}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let log = if fixture.log.try_exists()? {
                fixture.log()?
            } else {
                String::new()
            };
            assert_eq!(log.contains(&format!("\n{operation}\n")), accepted, "{log}");
            if accepted && operation == "create" {
                assert!(log.contains("--draft"));
            }
        }
    }
    Ok(())
}

#[test]
fn global_owner_identity_and_forks_preserve_upstream_rules() -> Result<()> {
    for (repository, accepted) in [
        (serde_json::json!({"id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},"fork":true}).to_string(), true),
        (serde_json::json!({"id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":1},"fork":false}).to_string(), false),
        (serde_json::json!({"id":37,"full_name":"other/project","owner":{"login":"other","id":1},"fork":false}).to_string(), false),
        (serde_json::json!({"id":37,"full_name":"34dipity/project","owner":{"login":"other","id":42_543_015},"fork":false}).to_string(), false),
        (serde_json::json!({"id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},"fork":null}).to_string(), false),
        ("{truncated".into(), false),
    ] {
        let fixture = Fixture::new(BODY)?;
        let output = fixture.personal_command("create")?
            .env("GH_FIXTURE_REPOSITORY", repository)
            .args(["--title","fix: preserve edits","--body-file"]).arg(&fixture.body)
            .args(["--head","feature"]).output()?;
        assert_eq!(output.status.success(), accepted, "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fixture.log()?.contains("\ncreate\n"), accepted);
    }
    Ok(())
}

#[test]
fn checked_preparation_does_not_publish_and_creation_requires_issues() -> Result<()> {
    let mut fixture = Fixture::new(&format!("Closes #23.\n\n{BODY}"))?;
    fixture.level = "critical";
    for issue in [false, true] {
        let mut command = fixture.personal_command("start")?;
        if issue {
            command.args(["--issue", "23"]);
        }
        let output = command.output()?;
        assert_eq!(
            output.status.success(),
            issue,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(!fixture.log()?.contains("\ncreate\n"));
    let output = fixture
        .personal_command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature", "--issue", "23"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("--draft"));
    let mut fixture = Fixture::new(BODY)?;
    fixture.level = "critical";
    let output = fixture
        .personal_command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature", "--issue", "23"])
        .output()?;
    assert!(!output.status.success());
    assert!(!fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

fn assert_context_replay_is_refused(
    root: &std::path::Path,
    home: &std::path::Path,
    paths: &[PathBuf],
    branch: &str,
) -> Result<()> {
    assert!(platform::issue_context::guard_for(root, &[PathBuf::from("other.rs")], home).is_err());
    assert!(
        platform::issue_context::guard_for(root, &[PathBuf::from("../outside.rs")], home).is_err()
    );
    git(root, &["branch", "other"])?;
    git(root, &["symbolic-ref", "HEAD", "refs/heads/other"])?;
    assert!(platform::issue_context::guard_for(root, paths, home).is_err());
    git(
        root,
        &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
    )?;
    git(
        root,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/34dipity/other.git",
        ],
    )?;
    assert!(platform::issue_context::guard_for(root, paths, home).is_err());
    Ok(())
}

#[test]
fn checked_issue_context_guards_scoped_edits_and_rejects_repo_hints_and_replay() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let paths = [PathBuf::from("body.md")];
    fs::create_dir_all(root.join(".pr-workflow"))?;
    fs::write(root.join(LEGACY_TRANSPORT), r#"{"schema":1,"receipts":[]}"#)?;
    assert!(
        platform::issue_context::guard_for(&root, &paths, fixture.context_home.path()).is_err()
    );
    fs::remove_dir_all(root.join(".pr-workflow"))?;
    fs::write(root.join("body.md"), "Prior authorized content.\n")?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let late = start.output()?;
    assert!(!late.status.success());
    assert!(String::from_utf8_lossy(&late.stderr).contains("lacks an earlier checked context"));
    assert!(!start.arg("--adopt-existing").output()?.status.success());
    let snapshot = platform::issue_context::snapshot(
        &root,
        platform::issue_context::Destination {
            repository: "34dipity/project".into(),
            repository_id: 37,
            owner_id: 42_543_015,
            required: true,
        },
        Some(23),
        &paths,
    )?;
    let (approval_path, approval) =
        platform::issue_context::adoption_request(&root, fixture.context_home.path(), &snapshot)?;
    fs::write(&approval_path, serde_json::to_vec(&approval)?)?;
    fs::write(root.join("body.md"), "Changed after approval.\n")?;
    assert!(!start.output()?.status.success());
    fs::write(root.join("body.md"), "Prior authorized content.\n")?;
    let output = start.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"])?, fixture.head);
    let stored = platform::issue_context::local_for(&root, fixture.context_home.path())?;
    assert_eq!(stored.receipts.len(), 1);
    let first = stored
        .receipts
        .first()
        .context("fixture checked context missing")?;
    let transport = serde_json::to_string(first)?;
    for private in [&root, fixture.context_home.path()] {
        let text = private.to_str().context("fixture private path")?;
        let encoded = serde_json::to_string(text)?;
        assert!(
            !transport.contains(text) && !first.signed_commit.contains(encoded.as_str()),
            "{transport}"
        );
    }
    let payload = serde_json::to_value(&first.context)?;
    for private in [
        "checkout",
        "common_git",
        "origin",
        "credentials",
        "topology",
    ] {
        assert!(payload.get(private).is_none(), "{payload}");
    }
    assert!(first.context.initial_dirty.contains_key("body.md"));
    assert!(first.context.adopted);
    assert!(!approval_path.exists());
    assert!(!start.output()?.status.success());
    platform::issue_context::guard_for(&root, &paths, fixture.context_home.path())?;
    fs::write(root.join("new-unregistered.rs"), "fn late_edit() {}\n")?;
    let mut later = fixture.personal_command("start")?;
    later.args(["--issue", "23", "--path", "new-unregistered.rs"]);
    let refused_late = later.output()?;
    assert!(!refused_late.status.success());
    assert!(String::from_utf8_lossy(&refused_late.stderr).contains("new-unregistered.rs"));
    fs::remove_file(root.join("new-unregistered.rs"))?;
    let restarted = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .output()?;
    assert!(
        restarted.status.success(),
        "{}",
        String::from_utf8_lossy(&restarted.stderr)
    );
    assert_context_replay_is_refused(
        &root,
        fixture.context_home.path(),
        &paths,
        &first.context.branch,
    )?;
    Ok(())
}

#[test]
fn integration_checks_authenticate_contexts_and_keep_multiple_issue_scopes() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let start = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .output()?;
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    let mut second = fixture.personal_command("start")?;
    second.args(["--issue", "24", "--path", "other.rs"]);
    second.env("GH_FIXTURE_ISSUE", serde_json::json!({"number":24,"title":"Keep the second input","body":"Preserve the second path.","state":"open","html_url":"https://github.com/34dipity/project/issues/24"}).to_string());
    let second = second.output()?;
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let stored = platform::issue_context::local_for(&root, fixture.context_home.path())?;
    assert_eq!(stored.receipts.len(), 2);
    platform::issue_context::guard_for(
        &root,
        &[PathBuf::from("body.md"), PathBuf::from("other.rs")],
        fixture.context_home.path(),
    )?;
    Ok(())
}

#[test]
fn native_fixture_checks_ignore_the_parent_github_event() -> Result<()> {
    let outer = Fixture::new("Outer CI repository.\n")?;
    let event = outer.context_home.path().join("event.json");
    fs::write(
        &event,
        serde_json::to_vec(&serde_json::json!({
            "repository":{"full_name":"34dipity/project"},
            "pull_request":{
                "base":{"repo":{"full_name":"34dipity/project"}},
                "head":{"ref":"feature","sha":outer.head}
            }
        }))?,
    )?;
    let output = fixture_process::command(std::env::current_exe()?, outer.directory.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "34dipity/project")
        .args([
            "--exact",
            "a_new_local_project_prepares_unborn_scoped_work_without_github",
            "change_gate_refuses_missing_forged_closed_and_unscoped_contexts",
            "every_worktree_of_a_repository_finds_the_context_of_its_branch",
            "issue_contexts_stay_in_owner_local_state_and_never_reach_a_clone",
            "issue_checks_use_the_actual_transaction_index_and_isolate_signature_objects",
            "working_change_checks_use_owner_context_and_cover_all_local_changes",
            "--test-threads=2",
            "--nocapture",
        ])
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("6 passed; 0 failed"), "{stdout}");
    Ok(())
}

#[test]
fn every_worktree_of_a_repository_finds_the_context_of_its_branch() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let branch = git(&root, &["symbolic-ref", "--short", "HEAD"])?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let variables: Vec<_> = start
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    let started = start.output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    git(&root, &["switch", "--quiet", "-c", "parking"])?;
    let parent = tempfile::tempdir()?;
    let worktree = parent.path().join("second");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            worktree.to_str().context("worktree path")?,
            &branch,
        ],
    )?;
    let worktree = platform::issue_context::checkout(&worktree)?;
    platform::issue_context::guard_for(
        &worktree,
        &[PathBuf::from("body.md")],
        fixture.context_home.path(),
    )?;
    fs::write(
        worktree.join("body.md"),
        "Changed in the second worktree.\n",
    )?;
    git(&worktree, &["add", "body.md"])?;
    let staged = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &worktree)
        .current_dir(&worktree)
        .envs(variables.iter().cloned())
        .args(["change-check", "--staged"])
        .output()?;
    assert!(
        staged.status.success(),
        "{}",
        String::from_utf8_lossy(&staged.stderr)
    );
    assert!(String::from_utf8_lossy(&staged.stdout).contains("bound to live issues"));
    assert!(!worktree.join(".pr-workflow").exists() && !root.join(".pr-workflow").exists());
    assert!(
        platform::issue_context::guard_for(
            &root,
            &[PathBuf::from("body.md")],
            fixture.context_home.path()
        )
        .is_err(),
        "the parking branch of the first worktree has no context"
    );
    Ok(())
}

#[test]
fn an_amended_start_commit_names_the_recorded_commit_and_a_working_recovery() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let paths = [PathBuf::from("body.md")];
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let variables: Vec<_> = start
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    let started = start.output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let recorded = fixture.head.clone();
    git(
        &root,
        &[
            "commit",
            "--quiet",
            "--amend",
            "--allow-empty",
            "-m",
            "amended",
        ],
    )?;
    let amended = git(&root, &["rev-parse", "HEAD"])?;
    fs::write(root.join("body.md"), "Work in progress.\n")?;
    let named = |text: &str| {
        text.contains(&format!(
            "issue-context start commit {recorded} is not an ancestor of feature at {amended}"
        )) && text.contains(&format!("git reset --soft {recorded}"))
            && text.contains("start the issue on a new branch")
            && !text.contains("signed-evidence Git failed")
    };
    let guarded = platform::issue_context::guard_for(&root, &paths, fixture.context_home.path())
        .expect_err("an amended start commit must refuse the edit");
    assert!(named(&format!("{guarded:#}")), "{guarded:#}");
    let restarted = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .output()?;
    let stderr = String::from_utf8_lossy(&restarted.stderr);
    assert!(!restarted.status.success() && named(&stderr), "{stderr}");
    git(&root, &["add", "body.md"])?;
    let checked = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &root)
        .current_dir(&root)
        .envs(variables.iter().cloned())
        .args(["change-check", "--staged"])
        .output()?;
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(!checked.status.success() && named(&stderr), "{stderr}");
    git(&root, &["reset", "--soft", &recorded])?;
    platform::issue_context::guard_for(&root, &paths, fixture.context_home.path())?;
    let recovered = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &root)
        .current_dir(&root)
        .envs(variables.iter().cloned())
        .args(["change-check", "--staged"])
        .output()?;
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    Ok(())
}

#[test]
fn working_change_checks_use_owner_context_and_cover_all_local_changes() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    fs::write(root.join("outside.rs"), "fn original() {}\n")?;
    git(&root, &["add", "outside.rs"])?;
    git(&root, &["commit", "--quiet", "-m", "tracked fixture"])?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23", "--path", "registered.rs"]);
    let variables: Vec<_> = start
        .get_envs()
        .filter_map(|(name, value)| value.map(|value| (name.to_owned(), value.to_owned())))
        .collect();
    let check = || -> Result<Output> {
        Ok(
            fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &root)
                .current_dir(&root)
                .envs(variables.iter().cloned())
                .arg("change-check")
                .output()?,
        )
    };
    let started = start.output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    assert!(!root.join(".pr-workflow").exists());
    fs::write(root.join("body.md"), "Changed registered input.\n")?;
    let unstaged = check()?;
    assert!(
        unstaged.status.success(),
        "{}",
        String::from_utf8_lossy(&unstaged.stderr)
    );
    git(&root, &["add", "body.md"])?;
    git(
        &root,
        &["restore", "--worktree", "--source=HEAD", "body.md"],
    )?;
    assert!(
        check()?.status.success(),
        "the actual staged change is included"
    );
    fs::write(root.join("registered.rs"), "fn registered() {}\n")?;
    assert!(
        check()?.status.success(),
        "registered untracked changes are included"
    );
    fs::write(root.join("unregistered.rs"), "fn unregistered() {}\n")?;
    let untracked = check()?;
    assert!(!untracked.status.success());
    assert_eq!(refusal(&untracked)["rule"], "pr.issue-context");
    assert!(String::from_utf8_lossy(&untracked.stderr).contains("unregistered.rs"));
    fs::remove_file(root.join("unregistered.rs"))?;
    fs::write(root.join("outside.rs"), "fn changed_outside() {}\n")?;
    let outside = check()?;
    assert!(!outside.status.success());
    assert!(String::from_utf8_lossy(&outside.stderr).contains("outside.rs"));
    git(&root, &["add", "outside.rs"])?;
    git(
        &root,
        &["restore", "--worktree", "--source=HEAD", "outside.rs"],
    )?;
    let staged = check()?;
    assert!(!staged.status.success());
    assert!(String::from_utf8_lossy(&staged.stderr).contains("outside.rs"));
    git(&root, &["restore", "--staged", "--worktree", "outside.rs"])?;
    assert!(check()?.status.success());
    git(&root, &["branch", "unregistered-branch"])?;
    git(
        &root,
        &["symbolic-ref", "HEAD", "refs/heads/unregistered-branch"],
    )?;
    let branch = check()?;
    assert!(!branch.status.success());
    assert!(String::from_utf8_lossy(&branch.stderr).contains("current branch"));
    Ok(())
}

#[test]
fn an_origin_change_during_signing_cannot_rebind_the_checked_destination() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let config = root.join(".git/config");
    let original = fs::read_to_string(&config)?;
    let changed = original.replace(
        "url = https://github.com/34dipity/project.git",
        "url = https://github.com/34dipity/other.git",
    );
    assert_ne!(original, changed);
    start
        .env("GH_FIXTURE_REWRITE_FILE", &config)
        .env(
            "GH_FIXTURE_REWRITE_ENDPOINT",
            "users/34dipity/ssh_signing_keys?per_page=100",
        )
        .env("GH_FIXTURE_REWRITE_CONTENT", changed);
    let refused = start.output()?;
    assert!(!refused.status.success());
    assert_eq!(refusal(&refused)["rule"], "pr.stack");
    assert!(!root.join(".pr-workflow").exists());
    fs::write(config, original)?;
    assert!(platform::issue_context::local_for(&root, fixture.context_home.path()).is_err());
    Ok(())
}

#[test]
fn change_gate_refuses_missing_forged_closed_and_unscoped_contexts() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let mut start = fixture.personal_command("start")?;
    start.args(["--issue", "23"]);
    let configured: Vec<_> = start
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    let check = || -> Result<Command> {
        let mut command =
            fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), fixture.directory.path());
        command
            .current_dir(&root)
            .envs(configured.iter().cloned())
            .args(["change-check", "--staged"]);
        Ok(command)
    };
    fs::write(root.join("body.md"), "Changed input.\n")?;
    git(&root, &["add", "body.md"])?;
    let missing = check()?.output()?;
    assert!(!missing.status.success());
    assert_eq!(refusal(&missing)["rule"], "pr.issue-context");
    git(&root, &["restore", "--staged", "--worktree", "body.md"])?;
    let output = start.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(root.join("body.md"), "Changed input.\n")?;
    git(&root, &["add", "body.md"])?;
    let accepted = check()?.output()?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let mut closed = check()?;
    closed.env("GH_FIXTURE_ISSUE", serde_json::json!({"number":23,"title":"Preserve edits","body":"Preserve the input.","state":"closed","html_url":"https://github.com/34dipity/project/issues/23"}).to_string());
    assert!(!closed.output()?.status.success());
    fs::write(root.join("unregistered.rs"), "fn unregistered() {}\n")?;
    git(&root, &["add", "unregistered.rs"])?;
    assert!(!check()?.output()?.status.success());
    let state = fixture
        .context_home
        .path()
        .join(".local/state/pr-workflow/contexts");
    let mut forged = 0;
    for entry in fs::read_dir(&state)? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "json")
            || path.to_string_lossy().contains(".adoption")
        {
            continue;
        }
        let mut local: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        local["manifest"]["receipts"][0]["context"]["scopes"]
            .as_array_mut()
            .context("fixture checked scopes")?
            .push("unregistered.rs".into());
        fs::write(&path, serde_json::to_vec(&local)?)?;
        forged += 1;
    }
    assert_eq!(forged, 1, "one repository state file");
    let refused = check()?.output()?;
    assert!(
        !refused.status.success(),
        "forged owner-local scopes fail their signature"
    );
    assert_eq!(refusal(&refused)["rule"], "pr.issue-context");
    Ok(())
}

#[test]
fn a_new_personal_start_does_not_reuse_an_old_fork_permission() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let mut fork = fixture.personal_command("start")?;
    fork.args(["--issue", "23"]).env("GH_FIXTURE_REPOSITORY", serde_json::json!({"id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},"fork":true}).to_string());
    let output = fork.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    platform::issue_context::guard_for(
        &root,
        &[PathBuf::from("other.rs")],
        fixture.context_home.path(),
    )?;
    let personal = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .output()?;
    assert!(
        personal.status.success(),
        "{}",
        String::from_utf8_lossy(&personal.stderr)
    );
    let active = platform::issue_context::local_for(&root, fixture.context_home.path())?;
    assert_eq!(active.receipts.len(), 1);
    assert!(
        active
            .receipts
            .first()
            .context("personal context missing")?
            .context
            .destination
            .required
    );
    assert!(
        platform::issue_context::guard_for(
            &root,
            &[PathBuf::from("other.rs")],
            fixture.context_home.path()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn issue_checks_use_the_actual_transaction_index_and_isolate_signature_objects() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let root = platform::issue_context::checkout(fixture.directory.path())?;
    let start = fixture
        .personal_command("start")?
        .args(["--issue", "23"])
        .output()?;
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    fs::write(root.join("body.md"), "Changed registered input.\n")?;
    git(&root, &["add", "body.md"])?;
    let configured = fixture.personal_command("start")?;
    let variables: Vec<_> = configured
        .get_envs()
        .filter_map(|(name, value)| value.map(|value| (name.to_owned(), value.to_owned())))
        .collect();
    let check = || -> Result<Command> {
        let mut command = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &root);
        command
            .current_dir(&root)
            .envs(variables.iter().cloned())
            .args(["change-check", "--staged"]);
        Ok(command)
    };
    let owned = fixture
        .context_home
        .path()
        .join("redirected-object-database");
    fs::create_dir_all(&owned)?;
    let mut ordinary = check()?;
    ordinary
        .env("GIT_COMMON_DIR", &owned)
        .env("GIT_OBJECT_DIRECTORY", &owned)
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &owned);
    let accepted = ordinary.output()?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert_eq!(fs::read_dir(&owned)?.count(), 0);
    let index = fixture.context_home.path().join("transaction-index");
    fs::write(root.join("unregistered.rs"), "fn unregistered() {}\n")?;
    for arguments in [vec!["read-tree", "HEAD"], vec!["add", "unregistered.rs"]] {
        let output = fixture_git::command("git", &root.join("gitconfig"))
            .current_dir(&root)
            .env("GIT_INDEX_FILE", &index)
            .args(arguments)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let refused = check()?.env("GIT_INDEX_FILE", &index).output()?;
    assert!(!refused.status.success());
    assert_eq!(refusal(&refused)["rule"], "pr.issue-context");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("unregistered.rs"));
    Ok(())
}

#[test]
fn authentication_quota_and_api_failures_stop_without_retry_or_publication() -> Result<()> {
    for operation in ["start", "create", "edit", "ready", "check"] {
        for (variable, value) in [
            ("GH_FIXTURE_USER", "{truncated"),
            ("GH_FIXTURE_USER", r#"{"login":"","id":42543015}"#),
            ("GH_FIXTURE_USER", r#"{"login":"34dipity","id":0}"#),
            ("GH_FIXTURE_FAILURE", "user"),
            ("GH_FIXTURE_FAILURE", "repos/34dipity/project"),
            ("GH_FIXTURE_FAILURE", "repos/34dipity/project/issues/23"),
            (
                "GH_FIXTURE_HEADERS",
                "HTTP/2.0 200 OK\nX-Ratelimit-Remaining: 9\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core",
            ),
            (
                "GH_FIXTURE_ISSUE_HEADERS",
                "HTTP/2.0 200 OK\nX-Ratelimit-Remaining: 0\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core",
            ),
            ("GH_FIXTURE_HEADERS", "HTTP/2.0 200 OK"),
            (
                "GH_FIXTURE_HEADERS",
                "HTTP/2.0 200 OK\nX-Ratelimit-Remaining: nope\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core",
            ),
            (
                "GH_FIXTURE_HEADERS",
                "HTTP/2.0 200 OK\nX-Ratelimit-Remaining: 4990\nX-Ratelimit-Remaining: 0\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core",
            ),
        ] {
            let fixture = Fixture::new(&format!("{BODY}\nCloses #23.\n"))?;
            let mut command = fixture.personal_command(operation)?;
            command.args(["--issue", "23"]).env(variable, value);
            match operation {
                "start" => {}
                "ready" | "check" => {
                    command.args(["--pr", "17"]).env("GH_FIXTURE_VIEW", serde_json::json!({
                        "title":"fix: preserve edits","body":fs::read_to_string(&fixture.body)?,"state":"OPEN","isDraft":true
                    }).to_string());
                }
                _ => {
                    command
                        .args(["--title", "fix: preserve edits", "--body-file"])
                        .arg(&fixture.body);
                    command.args(if operation == "create" {
                        ["--head", "feature"]
                    } else {
                        ["--pr", "17"]
                    });
                }
            }
            let output = command.output()?;
            assert!(!output.status.success(), "{operation}: {variable}");
            refusal(&output);
            let log = fixture.log()?;
            for mutation in ["create", "edit", "ready"] {
                assert!(!log.contains(&format!("\n{mutation}\n")), "{log}");
            }
            assert_eq!(
                log.matches("\nuser\n").count(),
                1,
                "authentication must not retry: {log}"
            );
            assert_bounded_authentication_reads(&log);
        }
    }
    let fixture = Fixture::new(BODY)?;
    let output = fixture.document("check", "fix: preserve edits")?;
    assert!(output.status.success());
    assert!(!fixture.log.try_exists()?);
    let fixture = Fixture::new(&format!("{BODY}\nCloses #23.\n"))?;
    let output = fixture.personal_command("create")?
        .env("GH_HOST", "enterprise.example.org")
        .env("GH_FIXTURE_HEADERS", "HTTP/2.0 200 OK\r\nx-ratelimit-remaining: 10\r\nx-ratelimit-reset: 1800000000\r\nx-ratelimit-resource: core")
        .args(["--issue","23","--title","fix: preserve edits","--body-file"]).arg(&fixture.body)
        .args(["--head","feature"]).output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fixture.log()?.matches("\nuser\n").count(), 1);
    Ok(())
}

fn assert_bounded_authentication_reads(log: &str) {
    const LEGACY_READ_LIMIT: usize = 5;
    const SIGNER_READ_LIMIT: usize = 2;
    const VIEW_READ_LIMIT: usize = 2;
    const REPOSITORY_READ_LIMIT: usize = 2;
    let calls: Vec<_> = log.split("invocation\n").skip(1).collect();
    let count = |prefix: &str| calls.iter().filter(|call| call.starts_with(prefix)).count();
    let signers = count("api\nusers/34dipity/ssh_signing_keys?per_page=100\n");
    let branch = count("api\nrepos/34dipity/project/branches/main\n");
    let threads = count("api\ngraphql\n--hostname\ngithub.com\n--include\n");
    // Each view reads the check suites of its head once.
    let suites = count("api\ngraphql\n--hostname\ngithub.com\n--input\n");
    let repository = count("api\nrepos/34dipity/project\n");
    let views = count("pr\nview\n");
    assert!(
        signers <= SIGNER_READ_LIMIT && branch <= 1 && threads <= 1,
        "bounded assessment reads: {log}"
    );
    assert!(
        views <= VIEW_READ_LIMIT && suites <= views && repository <= REPOSITORY_READ_LIMIT,
        "bounded source readbacks: {log}"
    );
    let assessment_reads = signers
        + branch
        + threads
        + suites
        + repository.saturating_sub(1)
        + views.saturating_sub(1);
    assert!(
        calls.len() - assessment_reads <= LEGACY_READ_LIMIT,
        "bounded original workflow reads: {log}"
    );
}

#[test]
fn invalid_documents_never_start_gh_and_check_has_no_effects() -> Result<()> {
    for (title, body) in [
        ("Repair edits", BODY),
        ("fix(): preserve edits", BODY),
        ("fix: preserve edits\nextra", BODY),
        ("fix: preserve edits", " \n"),
        ("fix: preserve edits", "<!-- Explain your change. -->"),
        ("fix: preserve edits", "## Changes\nTBD\n"),
        ("fix: TODO", BODY),
        ("fix: preserve edits", "Describe your changes here."),
        ("feat: <description>", BODY),
        ("feat: {{title}}", BODY),
        ("fix: preserve edits", "## Changes\n{{ description }}\n"),
        ("fix: preserve edits", "## Changes\n[TODO]\n"),
        (
            "fix: preserve edits",
            "## Changes\nTODO: describe the change\n",
        ),
    ] {
        let fixture = Fixture::new(body)?;
        for action in ["check", "create", "edit"] {
            let output = fixture.document(action, title)?;
            assert!(!output.status.success(), "{action}: {title}");
            refusal(&output);
            assert!(!fixture.log.try_exists()?);
        }
    }
    for title in [
        "fix: preserve edits",
        "feat(storage)!: replace the file format",
        "refactor(ui): simplify navigation",
        "custom: add a new task",
    ] {
        let fixture = Fixture::new(BODY)?;
        assert!(fixture.document("check", title)?.status.success());
        assert!(!fixture.log.try_exists()?);
    }
    Ok(())
}

#[test]
fn attribution_lines_are_refused_by_name_and_the_authors_own_lines_are_admitted() -> Result<()> {
    for form in [
        "Claude-Session: https://claude.ai/code/session_01Qesu",
        "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>",
        "🤖 Generated with [Claude Code](https://claude.com/claude-code)",
        "https://claude.ai/code/session_01Qesu",
    ] {
        let fixture = Fixture::new(&format!("{BODY}\n{form}\n"))?;
        for action in ["check", "create", "edit"] {
            let output = fixture.document(action, "fix: preserve edits")?;
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{action}: {form}");
            assert!(
                stderr.contains("body line 12") && stderr.contains(form),
                "{action}: {stderr}"
            );
            assert!(
                stderr.contains("pr.attribution refused") && stderr.contains("Delete that line"),
                "{stderr}"
            );
            assert!(!fixture.log.try_exists()?);
        }
    }
    let admitted = format!(
        "{BODY}\nCo-authored-by: Example User <example@example.com>\nThe CLAUDE.md contract mentions Claude.\n"
    );
    let fixture = Fixture::new(&admitted)?;
    for action in ["check", "create"] {
        let output = fixture.document(action, "fix: preserve edits")?;
        assert!(output.status.success(), "{action}");
    }
    Ok(())
}

#[test]
fn personal_destinations_refuse_prose_violations_before_publication() -> Result<()> {
    let fixture = Fixture::new(
        "## Why
As the owner requested, the parser keeps edits.

Closes #23.
",
    )?;
    for action in ["check", "create", "edit"] {
        let output = fixture
            .personal_command(action)?
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(match action {
                "create" => vec!["--issue", "23", "--head", "feature"],
                "edit" => vec!["--issue", "23", "--pr", "17"],
                _ => vec![],
            })
            .output()?;
        assert!(!output.status.success(), "{action}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Dotfiles.Attribution"), "{stderr}");
        assert!(stderr.contains("As the owner requested, the parser keeps edits."));
        assert!(stderr.contains("pr-workflow check"), "{stderr}");
        assert_eq!(refusal(&output)["rule"], "pr.failed");
        eprint!("{stderr}");
        let log = if fixture.log.try_exists()? {
            fixture.log()?
        } else {
            String::new()
        };
        assert!(
            !log.contains("\ncreate\n") && !log.contains("\nedit\n"),
            "{log}"
        );
        if action == "check" {
            assert!(log.is_empty(), "the local check stays offline");
        }
    }
    Ok(())
}

#[test]
fn external_destinations_and_forks_keep_their_own_writing_rules() -> Result<()> {
    let template = "## Checklist\nI have read the contributing guide, and we don't skip tests.\n";
    let fixture = Fixture::new(template)?;
    for action in ["check", "create", "edit"] {
        let output = fixture.document(action, "fix: preserve edits")?;
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let fork = serde_json::json!({
        "id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},"fork":true
    });
    let output = fixture
        .personal_command("create")?
        .env("GH_FIXTURE_REPOSITORY", fork.to_string())
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn only_complete_release_notes_exempt_live_pr_text_from_the_provenance_check() -> Result<()> {
    const OPEN: &str = "<!-- This is an auto-generated comment: release notes by coderabbit.ai -->";
    const MARK: &str = "<!-- coderabbit-ai-generated:v1 -->";
    const CLOSE: &str = "<!-- end of auto-generated comment: release notes by coderabbit.ai -->";
    let notes = format!("{OPEN}\n\n{MARK}\n\n## Changes\n\nPreserve the edit.\n\n{CLOSE}");
    let body = format!("{BODY}\nCloses #23.\n\n{notes}\n");
    let fixture = Fixture::new(BODY)?;
    let views = [
        (true, "DRAFT"),
        (true, "DRAFT"),
        (false, "CLEAN"),
        (false, "CLEAN"),
        (false, "MERGED"),
    ]
    .map(|(draft, state)| read(17, &fixture.head, draft, &body, PASSING, state))
    .join("\n");
    let output = fixture
        .personal_command("merge")?
        .args(["--pr", "17", "--interval", "0"])
        .env("GH_FIXTURE_VIEWS", views)
        .output()?;
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(mutations(&fixture.log()?), ["ready", "merge"]);

    let written = Fixture::new(&body)?.document("check", "fix: preserve edits")?;
    assert_eq!(refusal(&written)["rule"], "pr.provenance");
    for (content, accepted) in [
        (notes.replace('\n', "\r\n"), true),
        (format!("AI-assisted.\n{notes}"), false),
        (format!("{notes}\nAI-assisted."), false),
        (format!("{OPEN}\n{MARK}"), false),
        (format!("{OPEN}\n{MARK}\n{notes}"), false),
        (format!("> {OPEN}\n\nAI-assisted.\n\n{CLOSE}"), false),
        (format!("{OPEN}\n\nAI-assisted.\n\n- {CLOSE}"), false),
        (format!("```\n{OPEN}\n```\n{MARK}\n{CLOSE}"), false),
    ] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({
            "title":"fix: preserve edits","body":format!("{BODY}\n{content}\n"),"state":"OPEN","isDraft":false
        });
        let check = fixture
            .command("check")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?;
        assert_eq!(check.status.success(), accepted, "{content}");
        if !accepted {
            assert_eq!(refusal(&check)["rule"], "pr.provenance");
        }
    }
    Ok(())
}

#[test]
fn provenance_phrases_are_refused_in_pr_and_issue_documents() -> Result<()> {
    for phrase in ["AI-assisted", "generated by AI", "on behalf of the owner"] {
        let fixture = Fixture::new(&format!("{BODY}\nThis summary came {phrase}.\n"))?;
        for action in ["check", "create", "edit"] {
            let output = fixture.document(action, "fix: preserve edits")?;
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{action}: {phrase}");
            assert!(
                stderr.contains("pr.provenance refused")
                    && stderr.contains("Rewrite that sentence"),
                "{stderr}"
            );
            assert!(!fixture.log.try_exists()?);
        }
        for (action, extra) in [
            ("check", vec![]),
            ("create", vec![]),
            ("edit", vec!["--number", "23"]),
        ] {
            let output = fixture
                .personal_command(&format!("issue {action}"))?
                .args(["--title", "Keep edits", "--body-file"])
                .arg(&fixture.body)
                .args(&extra)
                .output()?;
            assert!(!output.status.success(), "issue {action}: {phrase}");
            assert_eq!(refusal(&output)["rule"], "pr.provenance", "issue {action}");
        }
    }
    let quoted = Fixture::new(&format!(
        "{BODY}\nOld notes mention `AI-assisted` reviews.\n"
    ))?;
    let output = quoted.document("check", "fix: preserve edits")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn issue_bodies_pass_the_checker_before_gh_publishes_them() -> Result<()> {
    let refused = Fixture::new("As the owner requested, the parser keeps edits.\n")?;
    for (action, extra) in [
        ("check", vec![]),
        ("create", vec![]),
        ("edit", vec!["--number", "23"]),
    ] {
        let output = refused
            .personal_command(&format!("issue {action}"))?
            .args(["--title", "Keep edits", "--body-file"])
            .arg(&refused.body)
            .args(&extra)
            .output()?;
        assert!(!output.status.success(), "{action}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("Dotfiles.Attribution")
                && stderr.contains("As the owner requested, the parser keeps edits.")
                && stderr.contains("pr-workflow issue check"),
            "{stderr}"
        );
        assert_eq!(refusal(&output)["rule"], "pr.failed");
        eprintln!("{}", stderr.lines().last().unwrap_or_default());
        let log = if refused.log.try_exists()? {
            refused.log()?
        } else {
            String::new()
        };
        assert!(!log.contains("\nissue\n"), "{log}");
    }
    let unfinished = Fixture::new("TODO\n")?;
    let output = unfinished
        .personal_command("issue create")?
        .args(["--title", "Keep edits", "--body-file"])
        .arg(&unfinished.body)
        .output()?;
    assert!(!output.status.success());
    assert!(!unfinished.log.try_exists()?);
    let undrawn = Fixture::new("The parser keeps every edit.\n")?;
    for (action, extra) in [
        ("check", vec![]),
        ("create", vec![]),
        ("edit", vec!["--number", "23"]),
    ] {
        let output = undrawn
            .personal_command(&format!("issue {action}"))?
            .args(["--title", "Keep edits", "--body-file"])
            .arg(&undrawn.body)
            .args(&extra)
            .output()?;
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(undrawn.log()?.contains("\nissue\n"));
    let accepted = Fixture::new(&format!("The parser keeps every edit.\n\n{DIAGRAM}\n"))?;
    for (action, extra) in [
        ("check", vec![]),
        ("create", vec![]),
        ("edit", vec!["--number", "23"]),
    ] {
        let output = accepted
            .personal_command(&format!("issue {action}"))?
            .args(["--title", "Keep edits", "--body-file"])
            .arg(&accepted.body)
            .args(&extra)
            .output()?;
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let log = accepted.log()?;
    assert!(
        log.contains("issue\ncreate\n--repo\n34dipity/project"),
        "{log}"
    );
    assert!(
        log.contains("issue\nedit\n23\n--repo\n34dipity/project"),
        "{log}"
    );
    assert!(log.contains("body:\nThe parser keeps every edit."), "{log}");
    let external = Fixture::new("I have read the contributing guide.\n")?;
    let output = external
        .command("issue create")?
        .args(["--title", "Keep edits", "--body-file"])
        .arg(&external.body)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn local_issue_images_attach_without_storage_branches() -> Result<()> {
    let fixture = Fixture::new("The parser preserves edits.\n\n![Preserved edits](after.png)\n")?;
    fs::write(
        fixture.body.with_file_name("after.png"),
        b"\x89PNG\r\n\x1a\nfixture",
    )?;
    let output = fixture
        .personal_command("issue create")?
        .env("GH_FIXTURE_VIEW", serde_json::json!({"body":"The parser preserves edits.\n\n![Preserved edits](https://github.com/user-attachments/assets/fixture)\n"}).to_string())
        .args(["--title", "Preserve edits", "--body-file"])
        .arg(&fixture.body)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    assert!(log.contains("\n--attach\n"), "{log}");
    assert!(log.contains("![Preserved edits]("), "{log}");
    assert!(!log.contains("/git/refs"), "{log}");
    Ok(())
}

#[test]
fn unchanged_local_image_references_fail_publication_readback() -> Result<()> {
    let fixture = Fixture::new("The parser preserves edits.\n\n![Preserved edits](after.png)\n")?;
    fs::write(
        fixture.body.with_file_name("after.png"),
        b"\x89PNG\r\n\x1a\nfixture",
    )?;
    let output = fixture
        .personal_command("issue create")?
        .args(["--title", "Preserve edits", "--body-file"])
        .arg(&fixture.body)
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("still references a local image"));
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 1);
    Ok(())
}

#[test]
fn a_partial_attachment_failure_preserves_the_created_identity_without_retry() -> Result<()> {
    let fixture = Fixture::new("The parser preserves edits.\n\n![Preserved edits](after.png)\n")?;
    fs::write(
        fixture.body.with_file_name("after.png"),
        b"\x89PNG\r\n\x1a\nfixture",
    )?;
    let url = "https://github.com/34dipity/project/issues/24";
    let output = fixture
        .personal_command("issue create")?
        .env("GH_FIXTURE_FAILURE", "create")
        .env("GH_FIXTURE_PARTIAL_URL", url)
        .args(["--title", "Preserve edits", "--body-file"])
        .arg(&fixture.body)
        .output()?;
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(url), "{error}");
    assert!(error.contains("inspect GitHub before retrying"), "{error}");
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 1);
    Ok(())
}

#[test]
fn completed_markdown_and_literal_marker_examples_are_accepted() -> Result<()> {
    let body = "## Changes\nSort the todo list and remove obsolete `FIXME` comments.\n\n<details>\n<summary>Validation results</summary>\nThe regression passed.\n</details>\n\n```yaml\nvalue: ${{ secrets.X }}\nTODO\n{{description}}\n```\n\n~~~text\n[insert description]\n~~~\n\nAn inline example uses `{{title}}` and `TBD`.\nThe Actions expression ${{ secrets.token }} stays literal.\n";
    let fixture = Fixture::new(body)?;
    for operation in ["check", "create", "edit"] {
        let output = fixture.document(operation, "feat: add todo list sorting")?;
        assert!(
            output.status.success(),
            "{operation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let view = serde_json::json!({"title":"feat: add todo list sorting","body":body,"state":"OPEN","isDraft":true});
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("\nready\n"));
    Ok(())
}

#[test]
fn ordinary_pr_descriptions_do_not_require_review_suppression() -> Result<()> {
    for action in ["create", "edit", "ready"] {
        let fixture = Fixture::new(BODY)?;
        let mut command = fixture.command(action)?;
        fs::write(&fixture.body, BODY)?;
        command.env(
            "GH_FIXTURE_VIEW",
            serde_json::json!({
                "title": "fix: preserve edits", "body": BODY,
                "state": "OPEN", "isDraft": true
            })
            .to_string(),
        );
        if action == "ready" {
            command.args(["--pr", "17"]);
        } else {
            command
                .args(["--title", "fix: preserve edits", "--body-file"])
                .arg(&fixture.body);
            command.args(if action == "create" {
                ["--head", "feature"]
            } else {
                ["--pr", "17"]
            });
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn every_importance_level_requires_a_completed_pr_review() -> Result<()> {
    for level in ["low", "medium", "high", "critical"] {
        let mut fixture = Fixture::new(BODY)?;
        fixture.level = level;
        fixture.reviewed = false;
        let output = fixture
            .command("check")?
            .args(["--pr", "17", "--final"])
            .output()?;
        assert!(!output.status.success(), "{level}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("no submitted CodeRabbit review"),
            "{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn ordinary_mentions_are_preserved_in_authored_documents() -> Result<()> {
    let body = format!("{BODY}\nReviewed with @reviewer.\n");
    let fixture = Fixture::new(&body)?;
    for operation in ["check", "create", "edit"] {
        let output = fixture.document(operation, "fix: preserve edits")?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(fixture.log()?.contains(&body));
    Ok(())
}

/// Each pause marker the user can set, and whether it pauses PR reviews.
const PAUSES: [(Option<&str>, bool); 4] = [
    (None, false),
    (Some("paused"), true),
    (Some("paused-pr"), true),
    (Some("paused-cli"), false),
];

impl Fixture {
    fn require_pr_review(&mut self, repository: &str) -> Result<()> {
        self.always_pr = true;
        let directory = self
            .directory
            .path()
            .join(".local/state/pr-workflow/review-policies")
            .join(repository.to_ascii_lowercase().replace('/', "__"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("policy.json"),
            serde_json::to_vec(&serde_json::json!({
                "repository": repository,
                "review": "always_pr",
                "reason": "Every PR in this repository requires CodeRabbit PR review."
            }))?,
        )?;
        Ok(())
    }
}

#[test]
fn repository_pr_policy_publishes_every_level_without_suppression() -> Result<()> {
    for level in ["low", "medium", "high", "critical"] {
        let mut fixture = Fixture::new(BODY)?;
        fixture.level = level;
        fixture.require_pr_review("owner/project")?;
        for operation in ["create", "edit"] {
            let mut command = fixture.command(operation)?;
            command
                .args(["--title", "fix: preserve edits", "--body-file"])
                .arg(&fixture.body);
            command.args(if operation == "create" {
                ["--head", "feature"]
            } else {
                ["--pr", "17"]
            });
            let output = command.output()?;
            assert!(
                output.status.success(),
                "{level} {operation}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let log = fixture.log()?;
        assert!(!log.contains("review:critical"), "{level}: {log}");
    }
    Ok(())
}

#[test]
fn every_importance_level_can_start_review_before_review_completion() -> Result<()> {
    for level in ["low", "medium", "high", "critical"] {
        let mut fixture = Fixture::new(BODY)?;
        fixture.level = level;
        fixture.require_pr_review("owner/project")?;
        for reviews in ["[]", r#"[{"commit_id":"stale","state":"COMMENTED"}]"#] {
            let mut command = fixture.command("ready")?;
            command
                .args(["--pr", "17"])
                .env("GH_FIXTURE_REVIEWS", reviews);
            let output = command.output()?;
            assert!(
                output.status.success(),
                "{level} {reviews}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    Ok(())
}

#[test]
fn repository_pr_policy_keeps_each_pause_scope_and_pool() -> Result<()> {
    for (marker, paused) in PAUSES {
        let mut fixture = Fixture::new(BODY)?;
        fixture.require_pr_review("owner/project")?;
        if let Some(marker) = marker {
            fixture.pause(marker)?;
        }
        let mut command = fixture.command("ready")?;
        command.args(["--pr", "17"]);
        let output = command.output()?;
        assert_eq!(
            output.status.success(),
            !paused,
            "{marker:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if let Some(marker) = marker {
            assert!(
                fixture
                    .directory
                    .path()
                    .join(".local/state/coderabbit-guard")
                    .join(marker)
                    .exists()
            );
        }
    }
    Ok(())
}

#[test]
fn repository_pr_policy_does_not_change_another_repository() -> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    fixture.require_pr_review("owner/another")?;
    let output = fixture
        .command("create")?
        .args([
            "--title",
            "fix: preserve edits",
            "--head",
            "feature",
            "--body-file",
        ])
        .arg(&fixture.body)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn repository_pr_policy_blocks_publication_during_a_pr_pause() -> Result<()> {
    for marker in ["paused", "paused-pr"] {
        let mut fixture = Fixture::new(BODY)?;
        fixture.require_pr_review("owner/project")?;
        fixture.pause(marker)?;
        for operation in ["create", "edit"] {
            let mut command = fixture.command(operation)?;
            command
                .args(["--title", "fix: preserve edits", "--body-file"])
                .arg(&fixture.body);
            command.args(if operation == "create" {
                ["--head", "feature"]
            } else {
                ["--pr", "17"]
            });
            let output = command.output()?;
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("paused by the user"));
        }
        assert_eq!(mutations(&fixture.log()?), [] as [String; 0]);
    }
    Ok(())
}

#[test]
fn repository_pr_policy_merges_only_with_current_review_and_never_inserts_suppression() -> Result<()>
{
    for marker in [None, Some("paused-pr"), Some("paused-cli")] {
        for reviewed in [false, true] {
            let mut fixture = Fixture::new(BODY)?;
            fixture.reviewed = reviewed;
            fixture.require_pr_review("34dipity/project")?;
            if let Some(marker) = marker {
                fixture.pause(marker)?;
            }
            let body = format!("{BODY}\nCloses #23.\n");
            let draft = marker == Some("paused-pr");
            let mut command = fixture.personal_command("merge")?;
            command.args(["--pr", "17", "--interval", "0"]).env(
                "GH_FIXTURE_VIEWS",
                [
                    read(17, &fixture.head, draft, &body, PASSING, "CLEAN"),
                    read(17, &fixture.head, draft, &body, PASSING, "CLEAN"),
                    read(17, &fixture.head, draft, &body, PASSING, "MERGED"),
                ]
                .join("\n"),
            );
            let output = command.output()?;
            let accepted = reviewed && marker != Some("paused-pr");
            assert_eq!(
                output.status.success(),
                accepted,
                "{marker:?} {reviewed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let log = fixture.log()?;
            assert_eq!(
                mutations(&log),
                if accepted {
                    vec!["merge"]
                } else {
                    Vec::<&str>::new()
                }
            );
        }
    }
    Ok(())
}

#[test]
fn a_high_pr_leaves_no_cli_history_for_a_later_repository_pr_policy() -> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    fixture.level = "high";
    let output = fixture
        .command("edit")?
        .args([
            "--pr",
            "17",
            "--title",
            "fix: preserve edits",
            "--body-file",
        ])
        .arg(&fixture.body)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fixture.require_pr_review("owner/project")?;
    fs::write(&fixture.body, BODY)?;
    for operation in ["edit", "check"] {
        let mut command = fixture.command(operation)?;
        command.args(["--pr", "17"]);
        if operation == "edit" {
            command
                .args(["--title", "fix: preserve edits", "--body-file"])
                .arg(&fixture.body);
        }
        // Automatic PR review creates no CLI history to carry.
        let output = command.output()?;
        assert!(
            !String::from_utf8_lossy(&output.stderr)
                .contains("prior high review history must be carried"),
            "{operation}"
        );
    }
    let record: serde_json::Value = serde_json::from_slice(&fs::read(
        fixture
            .directory
            .path()
            .join(".local/state/pr-workflow/assessments/owner__project/pr-17.json"),
    )?)?;
    assert_eq!(record["always_pr"], true);
    Ok(())
}

#[test]
fn paused_reviews_leave_publication_pending_without_changing_descriptions() -> Result<()> {
    for (marker, paused) in PAUSES {
        for operation in ["create", "edit", "ready"] {
            let fixture = Fixture::new(BODY)?;
            if let Some(marker) = marker {
                fixture.pause(marker)?;
            }
            let output = if operation == "ready" {
                fixture.command(operation)?.args(["--pr", "17"]).output()?
            } else {
                fixture.document(operation, "fix: preserve edits")?
            };
            assert_eq!(
                output.status.success(),
                !paused,
                "{marker:?} {operation}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let log = fixture.log()?;
            if paused {
                assert_eq!(mutations(&log), [] as [String; 0]);
            }
            assert!(
                !fixture
                    .directory
                    .path()
                    .join(".local/state/pr-workflow/pauses")
                    .exists()
            );
        }
    }
    Ok(())
}

#[test]
fn readiness_and_completion_wait_for_review_resumption() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    fixture.pause("paused-pr")?;
    for operation in ["ready", "check"] {
        let mut command = fixture.command(operation)?;
        command.args(["--pr", "17"]);
        if operation == "check" {
            command.arg("--final");
        }
        assert!(!command.output()?.status.success(), "{operation}");
    }
    fs::remove_file(
        fixture
            .directory
            .path()
            .join(".local/state/coderabbit-guard/paused-pr"),
    )?;
    for operation in ["ready", "check"] {
        let mut command = fixture.command(operation)?;
        command.args(["--pr", "17"]);
        if operation == "check" {
            command.arg("--final");
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{operation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn a_body_carrying_local_workflow_evidence_never_reaches_github() -> Result<()> {
    let marker = "<!-- pr-review-assessment: {\"object\":\"0\",\"raw\":\"r\"} -->";
    let fixture = Fixture::new(&format!("{BODY}\n{marker}\n"))?;
    let output = fixture.document("create", "fix: preserve edits")?;
    assert!(!output.status.success());
    assert_eq!(rule(&output), "pr.local-evidence");
    assert_eq!(
        mutations(&fs::read_to_string(&fixture.log).unwrap_or_default()),
        [] as [String; 0]
    );
    Ok(())
}

#[test]
fn local_create_is_draft_and_passes_the_checked_body_by_file() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = fixture.document("create", "fix: preserve `$(literal)` edits")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    assert!(log.contains("\n--draft\n"));
    assert!(log.contains("fix: preserve `$(literal)` edits"));
    assert!(log.contains(BODY));
    assert!(!log.contains(fixture.body.to_str().unwrap()));
    Ok(())
}

fn issue_link_fixture(fixture: &Fixture, original: &str) -> Result<Command> {
    let target = serde_json::json!({
        "id":37,"full_name":"34dipity/project","owner":{"login":"34dipity","id":42_543_015},
        "fork":false,"default_branch":"main"
    });
    let source = serde_json::json!({
        "id":73,"full_name":"contributor/project","owner":{"login":"contributor","id":1000},
        "fork":true,"source":{"id":37,"full_name":"34dipity/project"},"default_branch":"main"
    });
    let pull = serde_json::json!({
        "number":17,"html_url":"https://github.com/34dipity/project/pull/17",
        "title":"Contributor proposal","body":original,"state":"open","draft":true,
        "user":{"login":"contributor","id":1000},
        "head":{"ref":"feature","sha":fixture.head,"repo":source},
        "base":{"ref":"main","sha":fixture.base,"repo":target},
        "labels":[{"id":3,"name":"retained"}],
        "requested_reviewers":[{"id":41,"login":"reviewer"}],
        "requested_teams":[{"id":51,"slug":"reviewers"}]
    });
    let mut after = pull.clone();
    after["body"] = serde_json::json!(format!("{original}\nCloses #23.\n"));
    let repositories =
        format!("repos/34dipity/project={target}\nrepos/contributor/project={source}");
    let branches = format!(
        "repos/34dipity/project/branches/main={}\nrepos/contributor/project/branches/feature={}",
        serde_json::json!({"name":"main","commit":{"sha":fixture.base}}),
        serde_json::json!({"name":"feature","commit":{"sha":fixture.head}})
    );
    let mut command = fixture.command_at_repo("link-issue", "34dipity/project", false)?;
    command.args(["--pr", "17", "--issue", "23"])
        .env("GH_FIXTURE_REPOSITORIES", repositories)
        .env("GH_FIXTURE_BRANCHES", branches)
        .env("GH_FIXTURE_LINK_PULLS", format!("17={pull}\n17={pull}\n17={after}\n17={after}"))
        .env("GH_FIXTURE_ISSUE", serde_json::json!({
            "number":23,"html_url":"https://github.com/34dipity/project/issues/23","state":"open",
            "title":"Keep issue references","body":"Keep the selected issue linked to the proposal."
        }).to_string());
    Ok(command)
}

#[test]
fn the_repository_owner_links_an_external_pr_without_replacing_its_review_evidence() -> Result<()> {
    let original = "Contributor rationale.\n\n<!-- retained assessment marker -->\n";
    let fixture = Fixture::new(original)?;
    let output = issue_link_fixture(&fixture, original)?.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    let input = log
        .split("input:\n")
        .nth(1)
        .context("body-only JSON update missing")?;
    let input: serde_json::Value =
        serde_json::from_str(input.lines().next().context("JSON input missing")?)?;
    assert_eq!(
        input,
        serde_json::json!({"body":format!("{original}\nCloses #23.\n")})
    );
    assert_eq!(log.matches("\nPATCH\n").count(), 1);
    assert!(!log.contains("ssh_signing_keys"));
    assert!(!log.contains("\n--title\n"));
    Ok(())
}

fn alter_json_fixture(
    command: &mut Command,
    variable: &str,
    mut alter: impl FnMut(usize, &str, &mut serde_json::Value),
) -> Result<()> {
    let responses = command
        .get_envs()
        .find(|(name, _)| *name == variable)
        .and_then(|(_, value)| value)
        .and_then(|value| value.to_str())
        .context("JSON fixture responses missing")?
        .to_owned();
    let mut changed = Vec::new();
    for (index, line) in responses.lines().enumerate() {
        let (endpoint, value) = line
            .split_once('=')
            .context("fixture response endpoint missing")?;
        let mut value: serde_json::Value = serde_json::from_str(value)?;
        alter(index, endpoint, &mut value);
        changed.push(format!("{endpoint}={value}"));
    }
    command.env(variable, changed.join("\n"));
    Ok(())
}

#[test]
fn issue_link_accepts_a_stable_base_tip_beyond_the_pr_snapshot() -> Result<()> {
    for original in [BODY, "Contributor rationale.\n\nCloses #23.\n"] {
        let fixture = Fixture::new(original)?;
        let mut command = issue_link_fixture(&fixture, original)?;
        alter_json_fixture(
            &mut command,
            "GH_FIXTURE_BRANCHES",
            |_, endpoint, branch| {
                if endpoint == "repos/34dipity/project/branches/main" {
                    branch["commit"]["sha"] = serde_json::json!("d".repeat(40));
                }
            },
        )?;
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fixture.log()?.matches("\nPATCH\n").count(),
            usize::from(original == BODY)
        );
    }
    Ok(())
}

#[test]
fn issue_link_refuses_a_live_source_or_base_change_before_writing() -> Result<()> {
    for source in [false, true] {
        let fixture = Fixture::new(BODY)?;
        let mut command = issue_link_fixture(&fixture, BODY)?;
        let (endpoint, name, initial) = if source {
            (
                "repos/contributor/project/branches/feature",
                "feature",
                fixture.head.clone(),
            )
        } else {
            (
                "repos/34dipity/project/branches/main",
                "main",
                "d".repeat(40),
            )
        };
        let before = serde_json::json!({"name":name,"commit":{"sha":initial}});
        let after = serde_json::json!({"name":name,"commit":{"sha":"e".repeat(40)}});
        command.env(
            "GH_FIXTURE_LINK_BRANCHES",
            format!("{endpoint}={before}\n{endpoint}={after}"),
        );
        let record = refusal(&command.output()?);
        assert!(
            record["cause"].as_str().unwrap().contains("changed"),
            "{record}"
        );
        let log = fixture.log()?;
        assert_eq!(
            log.lines()
                .filter(|line| *line == format!("issue-link-branch {endpoint}"))
                .count(),
            2
        );
        assert!(!log.contains("\nPATCH\n"));
    }
    Ok(())
}

#[test]
fn issue_link_refuses_malformed_live_branch_identities() -> Result<()> {
    for source in [false, true] {
        for (pointer, value) in [
            ("/name", "other".to_owned()),
            ("/commit/sha", "short".to_owned()),
            ("/commit/sha", "g".repeat(40)),
        ] {
            let fixture = Fixture::new(BODY)?;
            let mut command = issue_link_fixture(&fixture, BODY)?;
            alter_json_fixture(
                &mut command,
                "GH_FIXTURE_BRANCHES",
                |_, endpoint, branch| {
                    if endpoint.contains("contributor") == source {
                        *branch.pointer_mut(pointer).unwrap() = serde_json::json!(value);
                    }
                },
            )?;
            assert!(
                !command.output()?.status.success(),
                "{source} {pointer} {value}"
            );
            assert!(!fixture.log()?.contains("\nPATCH\n"));
        }
    }
    Ok(())
}

#[test]
fn issue_link_refuses_a_different_numeric_owner_with_the_same_login() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = issue_link_fixture(&fixture, BODY)?
        .env("GH_FIXTURE_USER", r#"{"login":"34dipity","id":7}"#)
        .output()?;
    assert_eq!(refusal(&output)["rule"], "pr.owner");
    assert!(!fixture.log()?.contains("\nPATCH\n"));
    Ok(())
}

#[test]
fn issue_link_refuses_closed_or_misidentified_resources_before_writing() -> Result<()> {
    for (pointer, value, expected) in [
        ("/state", serde_json::json!("closed"), "pr.issue-link"),
        ("/number", serde_json::json!(18), "pr.failed"),
        (
            "/html_url",
            serde_json::json!("https://github.com/other/project/pull/17"),
            "pr.failed",
        ),
        ("/head/repo", serde_json::Value::Null, "pr.failed"),
        ("/base/repo/id", serde_json::json!(99), "pr.failed"),
        ("/head/sha", serde_json::json!("short"), "pr.failed"),
        ("/base/sha", serde_json::json!("short"), "pr.failed"),
        ("/head/ref", serde_json::json!("--help"), "pr.branch"),
        ("/user/id", serde_json::json!(0), "pr.failed"),
    ] {
        let fixture = Fixture::new(BODY)?;
        let mut command = issue_link_fixture(&fixture, BODY)?;
        alter_json_fixture(&mut command, "GH_FIXTURE_LINK_PULLS", |_, _, pull| {
            *pull.pointer_mut(pointer).unwrap() = value.clone();
        })?;
        assert_eq!(refusal(&command.output()?)["rule"], expected, "{pointer}");
        assert!(!fixture.log()?.contains("\nPATCH\n"));
    }
    for (state, url, expected) in [
        (
            "closed",
            "https://github.com/34dipity/project/issues/23",
            "pr.issue-link",
        ),
        (
            "open",
            "https://github.com/other/project/issues/23",
            "pr.failed",
        ),
    ] {
        let fixture = Fixture::new(BODY)?;
        let output = issue_link_fixture(&fixture, BODY)?.env("GH_FIXTURE_ISSUE", serde_json::json!({
            "number":23,"html_url":url,"state":state,"title":"Keep issue references","body":"Keep the reference."
        }).to_string()).output()?;
        assert_eq!(refusal(&output)["rule"], expected);
        assert!(!fixture.log()?.contains("\nPATCH\n"));
    }
    Ok(())
}

#[test]
fn issue_link_requires_the_contributor_repository_to_share_the_destination_network() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let mut command = issue_link_fixture(&fixture, BODY)?;
    alter_json_fixture(
        &mut command,
        "GH_FIXTURE_REPOSITORIES",
        |_, endpoint, repository| {
            if endpoint.contains("contributor") {
                repository["source"]["id"] = serde_json::json!(99);
            }
        },
    )?;
    assert!(!command.output()?.status.success());
    assert!(!fixture.log()?.contains("\nPATCH\n"));
    Ok(())
}

#[test]
fn issue_link_refuses_document_head_and_metadata_drift_before_writing() -> Result<()> {
    for (pointer, value) in [
        ("/body", serde_json::json!("Another editor's rationale.")),
        ("/title", serde_json::json!("Another title")),
        ("/head/sha", serde_json::json!("d".repeat(40))),
        ("/draft", serde_json::json!(false)),
        ("/user/id", serde_json::json!(99)),
        ("/labels", serde_json::json!([])),
        ("/requested_reviewers", serde_json::json!([])),
        ("/requested_teams", serde_json::json!([])),
    ] {
        let fixture = Fixture::new(BODY)?;
        let mut command = issue_link_fixture(&fixture, BODY)?;
        alter_json_fixture(&mut command, "GH_FIXTURE_LINK_PULLS", |index, _, pull| {
            if index == 1 {
                *pull.pointer_mut(pointer).unwrap() = value.clone();
            }
        })?;
        let record = refusal(&command.output()?);
        assert!(
            record["cause"].as_str().unwrap().contains("changed before"),
            "{pointer}: {record}"
        );
        assert!(!fixture.log()?.contains("\nPATCH\n"));
    }
    Ok(())
}

#[test]
fn issue_link_stops_after_an_uncertain_write_or_changed_readback_without_retrying() -> Result<()> {
    for scenario in ["transport", "acknowledgement", "readback"] {
        let fixture = Fixture::new(BODY)?;
        let mut command = issue_link_fixture(&fixture, BODY)?;
        if scenario == "transport" {
            command.env("GH_FIXTURE_LINK_WRITE_FAILURE", "1");
        } else {
            alter_json_fixture(&mut command, "GH_FIXTURE_LINK_PULLS", |index, _, pull| {
                if index == if scenario == "acknowledgement" { 2 } else { 3 } {
                    pull["body"] = serde_json::json!("Another editor's rationale.");
                }
            })?;
        }
        let record = refusal(&command.output()?);
        assert!(
            record["cause"]
                .as_str()
                .unwrap()
                .contains("before another write")
        );
        assert_eq!(fixture.log()?.matches("\nPATCH\n").count(), 1);
        if scenario != "readback" {
            assert_eq!(record["rule"], "pr.link-write");
            assert_eq!(fixture.log()?.matches("issue-link-read\n").count(), 3);
        }
    }
    Ok(())
}

#[test]
fn issue_link_keeps_an_existing_reference_without_a_write() -> Result<()> {
    let original = "Contributor rationale.\n\nCloses #23.\n";
    let fixture = Fixture::new(original)?;
    let output = issue_link_fixture(&fixture, original)?.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("already closes"));
    assert!(!fixture.log()?.contains("\nPATCH\n"));
    Ok(())
}

#[test]
fn issue_link_rejects_zero_numbers_before_any_github_request() -> Result<()> {
    for (pr, issue) in [("0", "23"), ("17", "0")] {
        let fixture = Fixture::new(BODY)?;
        let output = fixture
            .command_at_repo("link-issue", "34dipity/project", false)?
            .args(["--pr", pr, "--issue", issue])
            .output()?;
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(fs::read_to_string(&fixture.log).unwrap_or_default(), "");
    }
    Ok(())
}

#[test]
fn issue_link_accepts_a_null_existing_body() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let mut command = issue_link_fixture(&fixture, BODY)?;
    alter_json_fixture(&mut command, "GH_FIXTURE_LINK_PULLS", |index, _, pull| {
        pull["body"] = if index < 2 {
            serde_json::Value::Null
        } else {
            serde_json::json!("Closes #23.\n")
        };
    })?;
    let output = command.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    let input = log
        .split("input:\n")
        .nth(1)
        .context("JSON update missing")?;
    let input: serde_json::Value =
        serde_json::from_str(input.lines().next().context("JSON missing")?)?;
    assert_eq!(input, serde_json::json!({"body":"Closes #23.\n"}));
    Ok(())
}

#[test]
fn issue_link_preserves_body_prefixes_and_adds_one_separate_reference() -> Result<()> {
    for (original, expected) in [
        ("", "Closes #23.\n"),
        ("Rationale.", "Rationale.\n\nCloses #23.\n"),
        ("Rationale.\n", "Rationale.\n\nCloses #23.\n"),
        ("Rationale.\n\n", "Rationale.\n\nCloses #23.\n"),
        ("根拠。", "根拠。\n\nCloses #23.\n"),
        ("Rationale.\r\n", "Rationale.\r\n\nCloses #23.\n"),
        ("Rationale.\r\n\r\n", "Rationale.\r\n\r\nCloses #23.\n"),
        ("Rationale.\n\r\n", "Rationale.\n\r\nCloses #23.\n"),
        (
            "Closes other/project#23.\n",
            "Closes other/project#23.\n\nCloses #23.\n",
        ),
    ] {
        let fixture = Fixture::new(original)?;
        let mut command = issue_link_fixture(&fixture, original)?;
        alter_json_fixture(&mut command, "GH_FIXTURE_LINK_PULLS", |index, _, pull| {
            if index >= 2 {
                pull["body"] = serde_json::json!(expected);
            }
        })?;
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{original:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fixture.log()?;
        let input = log
            .split("input:\n")
            .nth(1)
            .context("JSON update missing")?;
        let input: serde_json::Value =
            serde_json::from_str(input.lines().next().context("JSON missing")?)?;
        assert_eq!(input, serde_json::json!({"body":expected}));
        assert!(input["body"].as_str().unwrap().starts_with(original));
        assert_eq!(log.matches("\nPATCH\n").count(), 1);
    }
    Ok(())
}

fn owned_work(
    number: u64,
    head: &str,
    base: &str,
    sha: &str,
    repository: &str,
) -> serde_json::Value {
    serde_json::json!({
        "number": number,
        "html_url": format!("https://github.com/{repository}/pull/{number}"),
        "user": {"login": "34dipity"},
        "head": {"ref": head, "sha": sha, "repo": {"id": 37, "full_name": repository}},
        "base": {"ref": base}
    })
}

fn work_unit_fixture() -> Result<(Fixture, PathBuf)> {
    let (fixture, checkout) = dependency_fixture()?;
    let scope = fixture.directory.path();
    for (branch, base) in [
        ("member", "feature"),
        ("first", "main"),
        ("second", "main"),
        ("third", "main"),
    ] {
        scoped_git(&checkout, scope, &["checkout", "-q", "-B", branch, base]);
        fs::write(checkout.join(format!("{branch}.txt")), branch)?;
        scoped_git(&checkout, scope, &["add", "."]);
        scoped_git(&checkout, scope, &["commit", "-q", "-m", branch]);
        scoped_git(&checkout, scope, &["push", "-q", "../remote.git", branch]);
    }
    Ok((fixture, checkout))
}

#[test]
fn binary_refresh_needs_no_skill_catalog_and_preserves_unrelated_files() -> Result<()> {
    let home = tempfile::tempdir()?;
    let unrelated = home.path().join("personal-setting.txt");
    fs::write(&unrelated, b"preserve the owner setting")?;
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_pr-workflow"));
    let source = platform::freshness::embedded().root;
    pr_workflow::install_binary(&source, binary, home.path())?;
    let installed = platform::freshness::Built::PrWorkflow.installed_binary(home.path());
    assert_eq!(
        Sha256::digest(fs::read(binary)?),
        Sha256::digest(fs::read(&installed)?)
    );
    let record: serde_json::Value = serde_json::from_slice(&fs::read(
        home.path()
            .join(".local/state/dotfiles/installed/pr-workflow"),
    )?)?;
    let stamp = platform::freshness::verify_artifact(
        &source,
        &installed,
        platform::freshness::Built::PrWorkflow,
    )?;
    assert_eq!(record["build"], serde_json::to_value(stamp)?);
    assert_eq!(fs::read(unrelated)?, b"preserve the owner setting");
    assert!(!home.path().join(".agents").exists());
    assert!(!home.path().join(".config/skill-ops").exists());
    Ok(())
}

#[test]
fn binary_refresh_refuses_a_foreign_source_before_replacing_the_installation() -> Result<()> {
    let home = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    fs::create_dir_all(source.path().join("crates/platform"))?;
    fs::write(
        source.path().join("crates/platform/Cargo.toml"),
        "[package]\nname = \"platform\"\n",
    )?;
    let installed = platform::freshness::Built::PrWorkflow.installed_binary(home.path());
    fs::create_dir_all(installed.parent().context("installed binary parent")?)?;
    fs::write(&installed, b"preserve the existing executable")?;
    let error = pr_workflow::install_binary(
        source.path(),
        std::path::Path::new(env!("CARGO_BIN_EXE_pr-workflow")),
        home.path(),
    )
    .expect_err("reject a different producing checkout");
    assert!(
        error.to_string().contains("producing checkout differs"),
        "{error:#}"
    );
    assert_eq!(fs::read(installed)?, b"preserve the existing executable");
    assert!(!home.path().join(".local/state/dotfiles/installed").exists());
    Ok(())
}

fn work_command(
    fixture: &Fixture,
    checkout: &std::path::Path,
    operation: &str,
    pulls: &serde_json::Value,
) -> Result<Command> {
    let mut command = fixture.personal_command(operation)?;
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(checkout)
        .env("HOME", fixture.context_home.path())
        .env("USERPROFILE", fixture.context_home.path())
        .env(
            "GIT_CONFIG_GLOBAL",
            fixture.directory.path().join("gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("PWF_FIXTURE_FETCH_CHECKOUT", checkout)
        .env(
            "PWF_FIXTURE_FETCH_BARE",
            fixture.directory.path().join("remote.git"),
        )
        .env("GH_FIXTURE_PULLS", pulls.to_string());
    Ok(command)
}

#[test]
fn stack_creation_retires_a_pending_independent_declaration() -> Result<()> {
    let (fixture, checkout) = work_unit_fixture()?;
    let parent = git(&checkout, &["rev-parse", "a"])?;
    let feature = git(&checkout, &["rev-parse", "feature"])?;
    fixture.assessment(&checkout, "34dipity/project", "feature", "member")?;
    scoped_git(
        &checkout,
        fixture.directory.path(),
        &["checkout", "-q", "member"],
    );
    let reported = serde_json::json!({
        "id":37,"full_name":"34dipity/Project","owner":{"login":"34dipity","id":42_543_015},
        "fork":false,"default_branch":"main"
    })
    .to_string();
    let pulls = serde_json::json!([
        owned_work(4, "a", "main", &parent, "34dipity/Project"),
        owned_work(5, "feature", "a", &feature, "34dipity/Project")
    ]);
    let started = work_command(&fixture, &checkout, "start", &pulls)?
        .env("GH_FIXTURE_REPOSITORY", &reported)
        .args([
            "--issue",
            "23",
            "--independent",
            "Pending explicit stack membership",
        ])
        .output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    let directory = fixture
        .context_home
        .path()
        .join(".local/state/pr-workflow/independent/34dipity__project");
    assert_eq!(fs::read_dir(&directory)?.count(), 1);
    let open = serde_json::json!([
        {"number":4,"headRefName":"a","baseRefName":"main","author":{"login":"34dipity"},"mergeable":"MERGEABLE"},
        {"number":5,"headRefName":"feature","baseRefName":"a","author":{"login":"34dipity"},"mergeable":"MERGEABLE"}
    ]);
    let output = creation_among_open_prs_command(
        &fixture,
        &checkout,
        "member",
        &open.to_string(),
        "feature",
        "stack create",
    )?
    .env("HOME", fixture.context_home.path())
    .env("USERPROFILE", fixture.context_home.path())
    .env("GH_FIXTURE_PULLS", pulls.to_string())
    .env("GH_FIXTURE_REPOSITORY", &reported)
    .args(["--base", "feature"])
    .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        fixture
            .stack_log()
            .contains("gh-stack link --base main 4 5 17")
    );
    assert_eq!(fs::read_dir(directory)?.count(), 0);
    Ok(())
}

#[test]
fn stack_link_retires_independent_records_only_after_exact_readback() -> Result<()> {
    for fault in ["none", "provider", "head", "base", "draft"] {
        let (fixture, checkout) = dependency_fixture()?;
        let parent = git(&checkout, &["rev-parse", "a"])?;
        let child = git(&checkout, &["rev-parse", "feature"])?;
        let assessments = fixture.assessment_records(
            &checkout,
            "34dipity/project",
            &[("a", "main"), ("feature", "a")],
        )?;
        let pulls = serde_json::json!([
            owned_work(4, "a", "main", &parent, "34dipity/project"),
            owned_work(5, "feature", "main", &child, "34dipity/project")
        ]);
        for (branch, head) in [("a", &parent), ("feature", &child)] {
            scoped_git(
                &checkout,
                fixture.directory.path(),
                &["checkout", "-q", branch],
            );
            let started = work_command(&fixture, &checkout, "start", &pulls)?
                .args([
                    "--issue",
                    "23",
                    "--independent",
                    "Temporarily separate work",
                ])
                .env("GH_FIXTURE_HEAD", head)
                .output()?;
            assert!(
                started.status.success(),
                "{}",
                String::from_utf8_lossy(&started.stderr)
            );
        }
        let directory = fixture
            .context_home
            .path()
            .join(".local/state/pr-workflow/independent/34dipity__project");
        assert_eq!(fs::read_dir(&directory)?.count(), 2);
        let body = Fixture::normalized_body(&fs::read_to_string(&fixture.body)?);
        let view = |head: &str, base: &str, draft: bool| {
            serde_json::json!({
                "title":"fix: preserve edits", "body":body, "state":"OPEN", "isDraft":draft,
                "headRefOid":head, "baseRefName":base
            })
        };
        let after = view(
            if fault == "head" { &parent } else { &child },
            if fault == "base" { "main" } else { "a" },
            fault != "draft",
        );
        let views = format!(
            "4={}\n4={}\n5={}\n5={}",
            view(&parent, "main", true),
            view(&parent, "main", true),
            view(&child, "main", true),
            after
        );
        let branches = format!(
            "repos/34dipity/project/branches/main={}\nrepos/34dipity/project/branches/a={}",
            serde_json::json!({"name":"main","commit":{"sha":git(&checkout, &["rev-parse", "main"])?}}),
            serde_json::json!({"name":"a","commit":{"sha":parent}})
        );
        let mut linking = work_command(&fixture, &checkout, "stack link", &pulls)?;
        linking
            .args(["--base", "main", "4", "5"])
            .env("GH_FIXTURE_VIEWS", views)
            .env("GH_FIXTURE_BRANCHES", branches)
            .env("GH_FIXTURE_ASSESSMENTS", assessments);
        if fault == "provider" {
            linking.env("GH_STACK_FIXTURE_EXIT", "42");
        }
        let output = linking.output()?;
        assert_eq!(
            output.status.success(),
            fault == "none",
            "{fault}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_dir(&directory)?.count(),
            if fault == "none" { 0 } else { 2 }
        );
        assert!(
            fixture
                .stack_log()
                .contains("gh-stack link --base main 4 5")
        );
        assert!(!fixture.stack_log().contains("--open"));
    }
    Ok(())
}

#[test]
fn already_linked_subsets_retire_only_after_exact_readback_without_provider_updates() -> Result<()>
{
    for fault in ["none", "head", "base", "draft", "title", "body"] {
        let (fixture, checkout) = work_unit_fixture()?;
        let parent = git(&checkout, &["rev-parse", "a"])?;
        let child = git(&checkout, &["rev-parse", "feature"])?;
        let descendant = git(&checkout, &["rev-parse", "member"])?;
        let assessments = fixture.assessment_records(
            &checkout,
            "34dipity/project",
            &[("feature", "a"), ("member", "feature")],
        )?;
        let separate = serde_json::json!([
            owned_work(4, "a", "main", &parent, "34dipity/project"),
            owned_work(5, "feature", "main", &child, "34dipity/project")
        ]);
        scoped_git(
            &checkout,
            fixture.directory.path(),
            &["checkout", "-q", "feature"],
        );
        let started = work_command(&fixture, &checkout, "start", &separate)?
            .args([
                "--issue",
                "23",
                "--independent",
                "Temporarily separate work",
            ])
            .env("GH_FIXTURE_HEAD", &child)
            .output()?;
        assert!(
            started.status.success(),
            "{}",
            String::from_utf8_lossy(&started.stderr)
        );
        let directory = fixture
            .context_home
            .path()
            .join(".local/state/pr-workflow/independent/34dipity__project");
        assert_eq!(fs::read_dir(&directory)?.count(), 1);
        let pulls = serde_json::json!([
            owned_work(4, "a", "main", &parent, "34dipity/project"),
            owned_work(5, "feature", "a", &child, "34dipity/project"),
            owned_work(6, "member", "feature", &descendant, "34dipity/project")
        ]);
        let body = Fixture::normalized_body(&fs::read_to_string(&fixture.body)?);
        let view = |head: &str, base: &str| {
            serde_json::json!({
                "title":"fix: preserve edits", "body":body, "state":"OPEN", "isDraft":true,
                "headRefOid":head, "baseRefName":base
            })
        };
        let mut after = view(&descendant, "feature");
        match fault {
            "head" => after["headRefOid"] = serde_json::json!(child),
            "base" => after["baseRefName"] = serde_json::json!("a"),
            "draft" => after["isDraft"] = serde_json::json!(false),
            "title" => after["title"] = serde_json::json!("fix: changed title"),
            "body" => after["body"] = serde_json::json!("Changed document."),
            _ => {}
        }
        let views = format!(
            "5={}\n5={}\n6={}\n6={}",
            view(&child, "a"),
            view(&child, "a"),
            view(&descendant, "feature"),
            after
        );
        let branches = format!(
            "repos/34dipity/project/branches/a={}\nrepos/34dipity/project/branches/feature={}",
            serde_json::json!({"name":"a","commit":{"sha":parent}}),
            serde_json::json!({"name":"feature","commit":{"sha":child}})
        );
        let output = work_command(&fixture, &checkout, "stack link", &pulls)?
            .args(["--base", "a", "5", "6"])
            .env("GH_FIXTURE_VIEWS", views)
            .env("GH_FIXTURE_BRANCHES", branches)
            .env("GH_FIXTURE_ASSESSMENTS", assessments)
            .env("GH_STACK_FIXTURE_EXIT", "42")
            .output()?;
        assert_eq!(
            output.status.success(),
            fault == "none",
            "{fault}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_dir(&directory)?.count(),
            usize::from(fault != "none")
        );
        assert!(!fixture.stack_log().contains("gh-stack link"));
    }
    Ok(())
}

#[test]
fn a_stack_counts_once_and_independent_units_obey_the_limit() -> Result<()> {
    let (fixture, checkout) = work_unit_fixture()?;
    let scope = fixture.directory.path();
    let create = |head: &str,
                  base: &str,
                  pulls: &serde_json::Value,
                  independent: bool,
                  number: u64|
     -> Result<Output> {
        scoped_git(&checkout, scope, &["checkout", "-q", head]);
        let open = pulls
            .as_array()
            .unwrap()
            .iter()
            .map(|pull| {
                serde_json::json!({
                    "number":pull["number"], "headRefName":pull["head"]["ref"],
                    "baseRefName":pull["base"]["ref"], "author":{"login":"34dipity"},
                    "mergeable":"MERGEABLE"
                })
            })
            .collect::<Vec<_>>();
        let mut command = create_among_open_prs_command(
            &fixture,
            &checkout,
            head,
            &serde_json::to_string(&open)?,
            base,
        )?;
        command.env("GH_FIXTURE_PULLS", pulls.to_string()).env(
            "GH_FIXTURE_CREATED",
            format!("https://github.com/34dipity/project/pull/{number}"),
        );
        if independent {
            command.args(["--independent", "Unrelated urgent correction"]);
        }
        Ok(command.output()?)
    };
    let first = create("first", "main", &serde_json::json!([]), true, 11)?;
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let pull = |number: u64, head: &str, base: &str| -> Result<serde_json::Value> {
        Ok(owned_work(
            number,
            head,
            base,
            &git(&checkout, &["rev-parse", head])?,
            "34dipity/project",
        ))
    };
    let mut pulls = serde_json::json!([
        pull(4, "a", "main")?,
        pull(5, "feature", "a")?,
        pull(11, "first", "main")?
    ]);
    let stacked = create("member", "feature", &pulls, false, 17)?;
    assert!(
        stacked.status.success(),
        "{}",
        String::from_utf8_lossy(&stacked.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stacked.stdout).contains("Open work: 2 unit(s), 3 owned PR(s)")
    );
    assert!(fixture.log()?.contains("\n--base\nfeature\n"));
    assert!(
        fixture
            .stack_log()
            .contains("gh-stack link --base main 4 5 17")
    );
    pulls
        .as_array_mut()
        .unwrap()
        .push(pull(17, "member", "feature")?);
    let second = create("second", "main", &pulls, true, 12)?;
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    pulls
        .as_array_mut()
        .unwrap()
        .push(pull(12, "second", "main")?);
    let record = refusal(&create("third", "main", &pulls, true, 13)?);
    assert_eq!(record["rule"], "pr.wip");
    assert!(record["cause"].as_str().unwrap().contains("3 work units"));
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 3);
    Ok(())
}

#[test]
fn invalid_work_inventories_never_reach_creation() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let pull = |number: u64, head: &str, base: &str| {
        owned_work(number, head, base, &fixture.base, "owner/project")
    };
    let duplicate = pull(4, "parent", "main");
    let mut missing_source = pull(4, "parent", "main");
    missing_source["head"]["repo"] = serde_json::Value::Null;
    let repeated_page = (1..=100)
        .map(|number| pull(number, &format!("branch-{number}"), "main"))
        .collect::<Vec<_>>();
    for (inventory, rule) in [
        (
            serde_json::json!([duplicate.clone(), duplicate]),
            "pr.failed",
        ),
        (
            serde_json::json!([pull(4, "left", "right"), pull(5, "right", "left")]),
            "pr.work-units",
        ),
        (
            serde_json::json!([
                pull(4, "root", "main"),
                pull(5, "left", "root"),
                pull(6, "right", "root")
            ]),
            "pr.work-units",
        ),
        (
            serde_json::json!([pull(4, "left", "main"), pull(5, "right", "main")]),
            "pr.work-units",
        ),
        (serde_json::json!([missing_source]), "pr.failed"),
        (serde_json::json!(repeated_page), "pr.failed"),
    ] {
        let output = fixture
            .command("create")?
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--head", "feature"])
            .env("GH_FIXTURE_PULLS", inventory.to_string())
            .output()?;
        assert_eq!(refusal(&output)["rule"], rule);
    }
    let log = fixture.log()?;
    assert!(!log.contains("\ncreate\n"));
    assert!(log.contains("&page=2"));
    Ok(())
}

#[test]
fn external_title_policy_requires_matching_repository_and_source() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let policy = fixture.directory.path().join("policy.json");
    for value in [
        r#"{"repository":"other/project","source":"https://example.org/contributing","reason":"Upstream requires a sentence."}"#,
        r#"{"repository":"owner/project","source":"","reason":"Upstream requires a sentence."}"#,
    ] {
        fs::write(&policy, value)?;
        let output = fixture
            .command("create")?
            .args(["--title", "Preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--head", "feature", "--title-policy"])
            .arg(&policy)
            .output()?;
        assert!(!output.status.success());
        assert!(!fixture.log.try_exists()?);
    }
    fs::write(
        &policy,
        r#"{"repository":"owner/project","source":"https://example.org/contributing","reason":"Upstream requires a sentence."}"#,
    )?;
    let output = fixture
        .command("create")?
        .args(["--title", "Preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature", "--title-policy"])
        .arg(&policy)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("--draft"));
    Ok(())
}

#[test]
fn ready_checks_live_contents_and_draft_state_before_mutation() -> Result<()> {
    for (title, body, state, draft, accepted) in [
        ("fix: preserve edits", BODY, "OPEN", true, true),
        ("Repair edits", BODY, "OPEN", true, false),
        (
            "fix: preserve edits",
            "<!-- instructions -->",
            "OPEN",
            true,
            false,
        ),
        ("fix: preserve edits", BODY, "CLOSED", true, false),
        ("fix: preserve edits", BODY, "OPEN", false, false),
    ] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":title,"body":body,"state":state,"isDraft":draft});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?;
        assert_eq!(
            output.status.success(),
            accepted,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fixture.log()?.contains("\nready\n"), accepted);
    }
    for (checks, accepted) in [
        (
            r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"state":"SUCCESS"}]"#,
            true,
        ),
        (r#"[{"status":"COMPLETED","conclusion":"NEUTRAL"}]"#, true),
        ("[]", true),
        (
            r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"IN_PROGRESS","conclusion":null}]"#,
            false,
        ),
        (r#"[{"status":"COMPLETED","conclusion":"FAILURE"}]"#, false),
        (
            r#"[{"status":"COMPLETED","conclusion":"CANCELLED"}]"#,
            false,
        ),
        (r#"[{"status":"COMPLETED","conclusion":"SKIPPED"}]"#, false),
        (r#"[{"state":"PENDING"}]"#, false),
        (r#"[{"state":"ERROR"}]"#, false),
    ] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .env("GH_FIXTURE_CHECKS", checks)
            .output()?;
        assert_eq!(output.status.success(), accepted, "{checks}");
        assert_eq!(fixture.log()?.contains("\nready\n"), accepted, "{checks}");
    }
    Ok(())
}

#[test]
fn ready_drops_a_check_run_that_a_newer_run_of_the_same_check_replaced() -> Result<()> {
    // Run 101 of the same workflow, event, and check replaced run 100, as a cancelled duplicate run is.
    let suites = r#"{"data":{"repository":{"object":{"checkSuites":{"pageInfo":{"hasNextPage":false},"nodes":[
        {"databaseId":1,"app":{"databaseId":15368},"workflowRun":{"databaseId":100,"event":"pull_request","workflow":{"databaseId":7}},"checkRuns":{"pageInfo":{"hasNextPage":false},"nodes":[{"databaseId":10,"name":"Checks"}]}},
        {"databaseId":2,"app":{"databaseId":15368},"workflowRun":{"databaseId":101,"event":"pull_request","workflow":{"databaseId":7}},"checkRuns":{"pageInfo":{"hasNextPage":false},"nodes":[{"databaseId":20,"name":"Checks"}]}}]}}}}}"#;
    let rollup = |older: &str, newer: &str| {
        format!(
            r#"[{{"status":"COMPLETED","conclusion":"{older}","name":"Checks","detailsUrl":"https://github.com/34dipity/project/actions/runs/100/job/10"}},{{"status":"COMPLETED","conclusion":"{newer}","name":"Checks","detailsUrl":"https://github.com/34dipity/project/actions/runs/101/job/20?pr=17"}}]"#
        )
    };
    for (checks, suites, accepted) in [
        (rollup("FAILURE", "SUCCESS"), Some(suites), true),
        (rollup("CANCELLED", "SUCCESS"), Some(suites), true),
        (rollup("SUCCESS", "FAILURE"), Some(suites), false),
        (rollup("FAILURE", "SUCCESS"), None, false),
        (
            rollup("FAILURE", "SUCCESS"),
            Some(&*suites.replace(
                "\"hasNextPage\":false},\"nodes\":[{\"databaseId\":20",
                "\"hasNextPage\":true},\"nodes\":[{\"databaseId\":20",
            )),
            false,
        ),
    ] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
        let mut command = fixture.command("ready")?;
        command
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .env("GH_FIXTURE_CHECKS", &checks);
        if let Some(suites) = suites {
            command.env("GH_FIXTURE_SUITES", suites);
        }
        let output = command.output()?;
        assert_eq!(
            output.status.success(),
            accepted,
            "{checks} {suites:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn ready_requires_every_required_check_of_the_base_to_pass() -> Result<()> {
    let rules = r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"required (ubuntu-latest)"},{"context":"lint"}]}},{"type":"deletion","parameters":null}]"#;
    for (checks, accepted) in [
        (
            r#"[{"name":"required (ubuntu-latest)","status":"COMPLETED","conclusion":"SUCCESS"},{"context":"lint","state":"SUCCESS"}]"#,
            true,
        ),
        (
            r#"[{"name":"required (ubuntu-latest)","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            false,
        ),
        (
            r#"[{"name":"other","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            false,
        ),
    ] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .env("GH_FIXTURE_CHECKS", checks)
            .env("GH_FIXTURE_RULES", rules)
            .output()?;
        assert_eq!(output.status.success(), accepted, "{checks}");
        assert_eq!(fixture.log()?.contains("\nready\n"), accepted, "{checks}");
        assert!(
            fixture
                .log()?
                .contains("repos/owner/project/rules/branches/main")
        );
        if !accepted {
            assert_eq!(rule(&output), "pr.checks");
        }
    }
    Ok(())
}

#[test]
fn a_push_between_the_read_and_ready_returns_the_pr_to_draft() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .env(
            "GH_FIXTURE_PUSHED_HEAD",
            "0000000000000000000000000000000000000001",
        )
        .output()?;
    assert!(!output.status.success());
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.head");
    let log = fixture.log()?;
    let marked = log
        .find("\nready\n--repo\nowner/project\n17\n")
        .context("ready")?;
    let undone = log.find("\n17\n--undo\n").context("undo")?;
    assert!(marked < undone, "{log}");
    let fixture = Fixture::new(BODY)?;
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .output()?;
    assert!(output.status.success());
    assert!(!fixture.log()?.contains("--undo"));
    Ok(())
}

#[test]
fn a_merged_pr_document_takes_corrections_against_the_issue_it_closed() -> Result<()> {
    let body = format!("{BODY}\nCloses #23.\n");
    for (state, accepted) in [("MERGED", true), ("OPEN", false)] {
        let fixture = Fixture::new(&body)?;
        let branch = git(fixture.directory.path(), &["branch", "--show-current"])?;
        let output = fixture
            .personal_command("edit")?
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--pr", "17", "--issue", "23"])
            .env(
                "GH_FIXTURE_ISSUE",
                serde_json::json!({
                    "number":23,"title":"Preserve edits","body":"The original input must survive edits.",
                    "state":"closed","html_url":"https://github.com/34dipity/project/issues/23"
                })
                .to_string(),
            )
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits", "body":body,
                    "state":state, "isDraft":false,
                    "author":{"login":"34dipity","is_bot":false},
                    "headRefName":branch, "headRepository":{"name":"project"},
                    "headRepositoryOwner":{"login":"34dipity"},
                    "isCrossRepository":false
                })
                .to_string(),
            )
            .output()?;
        assert_eq!(
            output.status.success(),
            accepted,
            "{state}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fixture.log()?.contains("\nedit\n17\n"), accepted, "{state}");
        if !accepted {
            assert_eq!(refusal(&output)["rule"], "pr.issue");
        }
    }
    Ok(())
}

#[test]
fn merged_pr_checks_validate_closed_issues_without_weakening_review() -> Result<()> {
    let linked = format!("{BODY}\nCloses #23.\n");
    for final_check in [false, true] {
        for (state, body, reviewed, expected_rule) in [
            ("MERGED", linked.as_str(), true, None),
            ("MERGED", BODY, true, Some("pr.body")),
            ("OPEN", linked.as_str(), true, Some("pr.issue")),
            ("CLOSED", linked.as_str(), true, Some("pr.issue")),
            (
                "MERGED",
                linked.as_str(),
                false,
                final_check.then_some("pr.review"),
            ),
        ] {
            let mut fixture = Fixture::new(body)?;
            fixture.reviewed = reviewed;
            let branch = git(fixture.directory.path(), &["branch", "--show-current"])?;
            let mut command = fixture.personal_command("check")?;
            command.args(["--pr", "17", "--issue", "23"]);
            if final_check {
                command.arg("--final");
            }
            let output = command
                .env(
                    "GH_FIXTURE_ISSUE",
                    serde_json::json!({
                        "number":23,"title":"Preserve edits","body":"The original input must survive edits.",
                        "state":"closed","html_url":"https://github.com/34dipity/project/issues/23"
                    })
                    .to_string(),
                )
                .env(
                    "GH_FIXTURE_VIEW",
                    serde_json::json!({
                        "title":"fix: preserve edits", "body":body,
                        "state":state, "isDraft":false,
                        "author":{"login":"34dipity","is_bot":false},
                        "headRefName":branch, "headRepository":{"name":"project"},
                        "headRepositoryOwner":{"login":"34dipity"},
                        "isCrossRepository":false
                    })
                    .to_string(),
                )
                .output()?;
            assert_eq!(
                output.status.success(),
                expected_rule.is_none(),
                "{state}, final={final_check}, reviewed={reviewed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if let Some(expected_rule) = expected_rule {
                assert_eq!(rule(&output), expected_rule);
            }
            assert_eq!(mutations(&fixture.log()?), Vec::<String>::new());
        }
    }
    Ok(())
}

#[test]
fn the_repository_owner_can_assess_a_bot_pull_request() -> Result<()> {
    let body = format!("{BODY}\nCloses #23.\n");
    for reported in ["project", "Project"] {
        let fixture = Fixture::new(&body)?;
        let branch = git(fixture.directory.path(), &["branch", "--show-current"])?;
        let mut command = fixture.personal_command("edit")?;
        let output = command
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--pr", "17", "--issue", "23"])
            .env(
                "GH_FIXTURE_REPOSITORY",
                serde_json::json!({
                    "id":37,"full_name":format!("34dipity/{reported}"),
                    "owner":{"login":"34dipity","id":42_543_015},
                    "fork":false,"default_branch":"main"
                })
                .to_string(),
            )
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits", "body":body,
                    "state":"OPEN", "isDraft":true,
                    "author":{"login":"app/renovate","is_bot":true},
                    "headRefName":branch, "headRepository":{"name":reported},
                    "headRepositoryOwner":{"login":"34dipity"},
                    "isCrossRepository":false
                })
                .to_string(),
            )
            .output()?;
        assert!(
            output.status.success(),
            "{reported}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fixture.log()?;
        assert!(log.contains("users/34dipity/ssh_signing_keys"));
        assert!(!log.contains("users/app/renovate/ssh_signing_keys"));
        assert!(log.contains("\nedit\n17\n"));
    }
    Ok(())
}

#[test]
fn bot_assessments_refuse_other_accounts_and_cross_repository_sources() -> Result<()> {
    for (repo, source) in [
        ("owner/project", Some(false)),
        ("34dipity/project", Some(true)),
        ("34dipity/project", None),
    ] {
        let fixture = Fixture::new(BODY)?;
        let mut command = fixture.command_for_repo("edit", repo)?;
        let output = command
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--pr", "17"])
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits", "body":BODY,
                    "state":"OPEN", "isDraft":true,
                    "author":{"login":"app/renovate","is_bot":true},
                    "isCrossRepository":source
                })
                .to_string(),
            )
            .output()?;
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("bot assessments require the authenticated repository owner"),
            "{error}"
        );
        assert!(!fixture.log()?.contains("\nedit\n17\n"));
    }
    Ok(())
}

#[test]
fn a_human_pull_request_keeps_the_original_signer() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let mut command = fixture.command_for_repo("edit", "34dipity/project")?;
    let output = command
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--pr", "17"])
        .env(
            "GH_FIXTURE_VIEW",
            serde_json::json!({
                "title":"fix: preserve edits", "body":BODY,
                "state":"OPEN", "isDraft":true,
                "author":{"login":"other-user","is_bot":false},
                "isCrossRepository":false
            })
            .to_string(),
        )
        .output()?;
    assert!(!output.status.success());
    let log = fixture.log()?;
    assert!(log.contains("users/other-user/ssh_signing_keys"));
    assert!(!log.contains("\nedit\n17\n"));
    Ok(())
}

#[test]
fn edit_and_gh_failure_preserve_one_attempt_and_report_the_failure() -> Result<()> {
    for operation in ["create", "edit"] {
        let fixture = Fixture::new(BODY)?;
        let mut command = fixture.command(operation)?;
        command
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body);
        if operation == "create" {
            command.args(["--head", "feature"]);
        } else {
            command.args(["--pr", "17"]);
        }
        let output = command.env("GH_FIXTURE_FAILURE", operation).output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("42"));
        // Creation also reads the open PRs of the user for the work-in-progress limit and lists the open PRs it could depend on.
        assert_eq!(fixture.log()?.matches("\nuser\n").count(), 1);
        assert_eq!(
            fixture.log()?.matches(&format!("\n{operation}\n")).count(),
            1
        );
    }
    let fixture = Fixture::new(BODY)?;
    assert!(
        fixture
            .document("edit", "fix: preserve edits")?
            .status
            .success()
    );
    assert!(fixture.log()?.contains("\nedit\n17\n"));
    Ok(())
}

#[test]
fn live_final_check_is_read_only_and_rejects_malformed_or_pending_documents() -> Result<()> {
    for (response, accepted) in [
        (serde_json::json!({"title":"fix: preserve edits", "body":BODY,"state":"OPEN","isDraft":false}).to_string(), true),
        (serde_json::json!({"title":"fix: unfinished", "body":"TODO","state":"OPEN","isDraft":false}).to_string(), false),
        ("{truncated".into(), false),
        (r#"{"title":"fix: preserve edits","body":null,"state":"OPEN","isDraft":true}"#.into(), false),
    ] {
        let fixture = Fixture::new(BODY)?;
        let output = fixture.command("check")?.args(["--pr", "17", "--final"]).env("GH_FIXTURE_VIEW", response).output()?;
        assert_eq!(output.status.success(), accepted);
        assert_eq!(fixture.log()?.matches("\nuser\n").count(), 1);
        assert!(fixture.log()?.contains("\nview\n"));
    }
    for failure in ["view", "ready"] {
        let fixture = Fixture::new(BODY)?;
        let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .env("GH_FIXTURE_FAILURE", failure)
            .output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("42"));
        assert_eq!(fixture.log()?.matches(&format!("\n{failure}\n")).count(), 1);
    }
    Ok(())
}

#[test]
fn document_edits_with_open_findings_keep_completion_blocked() -> Result<()> {
    let body = format!("{BODY}\nReview findings remain open during the repair.\n\nCloses #23.\n");
    for outdated in [false, true] {
        let fixture = Fixture::new(&body)?;
        let graph = serde_json::json!({"data":{"repository":{"pullRequest":{
            "headRefOid":fixture.head,"reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{
                "id":"thread-fixture-1","isResolved":false,"isOutdated":outdated,
                "comments":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"author":{"login":"coderabbitai"},"body":"The supported invariant still needs its fix."}]}
            }]}
        }}}});
        let output = fixture
            .personal_command("edit")?
            .args(["--title", "fix: document pending repairs", "--body-file"])
            .arg(&fixture.body)
            .args(["--pr", "17", "--issue", "23"])
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits", "body":body,
                    "state":"OPEN", "isDraft":true
                })
                .to_string(),
            )
            .env("GH_FIXTURE_GRAPHQL", graph.to_string())
            .output()?;
        assert!(
            output.status.success(),
            "outdated={outdated}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let edited = Fixture::normalized_body(&body);
        let log = fixture.log()?;
        assert_eq!(mutations(&log), ["edit"]);
        assert!(log.contains(&edited));
        assert!(!log.contains("resolveReviewThread"));
        for operation in ["check", "ready", "merge"] {
            let mut command = fixture.personal_command(operation)?;
            command.args(["--pr", "17", "--issue", "23"]);
            if operation == "check" {
                command.arg("--final");
            } else if operation == "merge" {
                command.args(["--interval", "0", "--timeout", "0"]);
            }
            let output = command
                .env(
                    "GH_FIXTURE_VIEWS",
                    read(
                        17,
                        &fixture.head,
                        operation != "merge",
                        &edited,
                        PASSING,
                        "CLEAN",
                    ),
                )
                .env("GH_FIXTURE_GRAPHQL", graph.to_string())
                .output()?;
            assert!(!output.status.success(), "{operation}, outdated={outdated}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("unresolved"),
                "{operation}, outdated={outdated}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(mutations(&fixture.log()?), ["edit"]);
        }
    }
    Ok(())
}

#[test]
fn standing_suppression_never_hides_an_unresolved_outdated_bot_thread() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    for (resolved, accepted) in [(false, false), (true, true)] {
        let graph = serde_json::json!({"data":{"repository":{"pullRequest":{
            "headRefOid":fixture.head,"reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{
                "id":"thread-fixture-1","isResolved":resolved,"isOutdated":true,
                "comments":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"author":{"login":"coderabbitai"},"body":"The supported invariant still needs its fix."}]}
            }]}
        }}}});
        let output = fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .env("GH_FIXTURE_GRAPHQL", graph.to_string())
            .output()?;
        assert_eq!(
            output.status.success(),
            accepted,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if !accepted {
            assert!(!fixture.log()?.contains("\nready\n"));
            assert!(String::from_utf8_lossy(&output.stderr).contains("unresolved"));
        }
    }
    Ok(())
}

struct ReviewComparisonCase {
    rebase: bool,
    forward: serde_json::Value,
    reverse: Option<serde_json::Value>,
    unresolved: bool,
    refusal: Option<&'static str>,
}

fn review_comparison_cases() -> Vec<ReviewComparisonCase> {
    vec![
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::Value::Array(vec![
                serde_json::json!({"filename":"body.md"});
                rules::review_routing_rules::COMPARE_FILE_LIMIT
            ]),
            reverse: None,
            unresolved: false,
            refusal: Some("no partial review credit"),
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::Value::Null,
            reverse: None,
            unresolved: false,
            refusal: Some("comparison file inventory is unavailable or malformed"),
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::json!([{"filename":"body.md"}]),
            reverse: None,
            unresolved: false,
            refusal: None,
        },
        ReviewComparisonCase {
            rebase: true,
            forward: serde_json::json!([{"filename":"upstream.md"},{"filename":"body.md"}]),
            reverse: Some(serde_json::json!([{"filename":"body.md"}])),
            unresolved: false,
            refusal: None,
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::json!([{"filename":"unreviewed.rs"}]),
            reverse: None,
            unresolved: false,
            refusal: Some("outside the prior full"),
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::json!([{"filename":"body.md","previous_filename":"unreviewed.rs"}]),
            reverse: None,
            unresolved: false,
            refusal: Some("unreviewed.rs"),
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::json!([]),
            reverse: Some(serde_json::json!([{"filename":"unreviewed.rs"}])),
            unresolved: false,
            refusal: Some("unreviewed.rs"),
        },
        ReviewComparisonCase {
            rebase: false,
            forward: serde_json::json!([{"filename":"body.md"}]),
            reverse: None,
            unresolved: true,
            refusal: Some("unresolved"),
        },
    ]
}

fn reviewed_head_fixture(rebase: bool) -> Result<(Fixture, String, serde_json::Value)> {
    let mut fixture = Fixture::new(BODY)?;
    fixture.level = "critical";
    let root = fixture.directory.path();
    let reviewed_head = fixture.head.clone();
    let reviewed_base = fixture.base.clone();
    if rebase {
        git(root, &["checkout", "--quiet", "--detach", &reviewed_base])?;
        fs::write(root.join("upstream.md"), "An upstream change.\n")?;
        git(root, &["add", "upstream.md"])?;
        git(root, &["commit", "--quiet", "-m", "upstream"])?;
        fixture.base = git(root, &["rev-parse", "HEAD"])?;
        fs::write(root.join("body.md"), BODY)?;
    } else {
        fs::write(
            root.join("body.md"),
            format!("{BODY}\nA reviewed correction.\n"),
        )?;
    }
    git(root, &["add", "body.md"])?;
    git(root, &["commit", "--quiet", "-m", "updated"])?;
    fixture.head = git(root, &["rev-parse", "HEAD"])?;
    let review_body = format!(
        "**Actionable comments posted: 1**\n- **Run ID**: `00000000-0000-0000-0000-000000000001`\nReviewing files that changed from the base of the PR and between {reviewed_base} and {reviewed_head}.\n<summary>📒 Files selected for processing (1)</summary>\n* `body.md`\n</details>\n<!-- This is an auto-generated comment by CodeRabbit for review status -->"
    );
    let reviews = serde_json::json!([{
        "id":1,"user":{"login":"coderabbitai[bot]"},"commit_id":reviewed_head,
        "state":"CHANGES_REQUESTED","submitted_at":"2026-10-26T00:00:00Z","body":review_body
    }]);
    Ok((fixture, reviewed_head, reviews))
}

#[test]
fn check_runs_admit_current_head_reviews_and_empty_submitted_approvals() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    for empty_approval in [false, true] {
        let mut command = fixture.command("check")?;
        command
            .args(["--pr", "17", "--final"])
            .env("GH_FIXTURE_STATUSES", "[]")
            .env(
                "GH_FIXTURE_CHECK_RUNS",
                serde_json::json!({"total_count":1,"check_runs":[{
                    "id":131_069_924_302_u64,"app":{"id":347_564,"slug":"coderabbitai"},
                    "name":"CodeRabbit","head_sha":fixture.head,
                    "status":"completed","conclusion":"success",
                    "started_at":"2026-10-26T00:00:00Z",
                    "completed_at":"2026-10-26T00:01:00Z",
                    "output":{"title":"Finished","summary":"Result: Success - Review completed\nRun ID: `fixture`"}
                }]}).to_string(),
            );
        if empty_approval {
            command.env(
                "GH_FIXTURE_REVIEWS",
                serde_json::json!([{
                    "id":1,"user":{"login":"coderabbitai[bot]"},"commit_id":fixture.head,
                    "state":"APPROVED","submitted_at":"2026-10-26T00:00:59Z","body":""
                }])
                .to_string(),
            );
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "empty approval {empty_approval}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fs::read_to_string(&fixture.log)?;
        assert!(
            log.contains(&format!("/commits/{}/check-runs?", fixture.head)),
            "{log}"
        );
    }
    Ok(())
}

#[test]
fn check_run_pagination_requires_a_complete_stable_inventory() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let run = serde_json::json!({
        "id":101,"app":{"id":347_564,"slug":"coderabbitai"},
        "name":"CodeRabbit","head_sha":fixture.head,
        "status":"completed","conclusion":"success",
        "started_at":"2026-10-26T00:00:00Z",
        "completed_at":"2026-10-26T00:01:00Z",
        "output":{"summary":"Result: Success - Review completed"}
    });
    let other_runs: Vec<_> = (1..=100)
        .map(|id| {
            let mut other = run.clone();
            other["id"] = serde_json::json!(id);
            other["app"]["id"] = serde_json::json!(1);
            other
        })
        .collect();
    for case in [
        "complete",
        "truncated",
        "changed-count",
        "duplicate",
        "oversized",
    ] {
        let total = if case == "oversized" { 2001 } else { 101 };
        let first = serde_json::json!({"total_count":total,"check_runs":other_runs});
        let mut second = serde_json::json!({"total_count":total,"check_runs":[run]});
        if case == "truncated" {
            second["check_runs"] = serde_json::json!([]);
        } else if case == "changed-count" {
            second["total_count"] = serde_json::json!(100);
        } else if case == "duplicate" {
            second["check_runs"][0]["id"] = serde_json::json!(1);
        }
        let endpoint = format!(
            "repos/owner/project/commits/{}/check-runs?filter=all&per_page=100&page=",
            fixture.head
        );
        let output = fixture
            .command("check")?
            .args(["--pr", "17", "--final"])
            .env("GH_FIXTURE_STATUSES", "[]")
            .env(
                "GH_FIXTURE_CHECK_RUN_PAGES",
                format!("{endpoint}1={first}\n{endpoint}2={second}"),
            )
            .output()?;
        assert_eq!(
            output.status.success(),
            case == "complete",
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if case == "complete" {
            assert!(fs::read_to_string(&fixture.log)?.contains(&format!("{endpoint}2")));
        }
    }
    Ok(())
}

#[test]
fn automatic_incremental_reviews_accept_completion_and_preserve_open_findings() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let body = format!(
        "<!-- coderabbit-ai-generated:v1 -->\n\n<!-- This is an auto-generated comment: summarize by coderabbit.ai -->\n<!-- recent_review_status_start -->\n\nNo actionable comments were generated in the recent review.\n\n<!-- recent_review_status_end -->\n<!-- recent_review_start -->\n- **Run ID**: `00000000-0000-0000-0000-000000000001`\nReviewing files that changed from the base of the PR and between {0} and {0}.\n<summary><strong><picture><img src=\"icon.svg\"></picture> Files selected for processing: 1</strong></summary>\n* `changed.rs`\n</details>\n<!-- recent_review_end -->",
        fixture.head
    );
    let summaries = serde_json::json!([{
        "id":1,"user":{"login":"coderabbitai[bot]"},
        "updated_at":"2026-10-26T00:02:00Z","body":body
    }]);
    for case in [
        "no-submitted-review",
        "incremental-review",
        "submitted-incremental-review",
        "open-finding",
    ] {
        let mut command = fixture.command("check")?;
        command
            .args(["--pr", "17", "--final"])
            .env("GH_FIXTURE_REVIEWS", "[]")
            .env("GH_FIXTURE_REVIEW_SUMMARIES", summaries.to_string());
        if matches!(case, "incremental-review" | "submitted-incremental-review") {
            let incremental = format!(
                "**Actionable comments posted: 0**\n- **Run ID**: `00000000-0000-0000-0000-000000000002`\nReviewing files that changed from the base of the PR and between {0} and {0}.\n<summary>📒 Files selected for processing (1)</summary>\n* `changed.rs`\n</details>\n<!-- This is an auto-generated comment by CodeRabbit for review status -->",
                fixture.head
            );
            command.env(
                "GH_FIXTURE_REVIEWS",
                serde_json::json!([{
                    "id":1,"user":{"login":"coderabbitai[bot]"},"commit_id":fixture.head,
                    "state":"COMMENTED","submitted_at":"2026-10-26T00:00:00Z","body":incremental
                }])
                .to_string(),
            );
        }
        if case == "submitted-incremental-review" {
            command.env("GH_FIXTURE_REVIEW_SUMMARIES", "[]");
        }
        if case == "open-finding" {
            command.env("GH_FIXTURE_GRAPHQL", serde_json::json!({"data":{"repository":{"pullRequest":{
                "headRefOid":fixture.head,
                "reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{
                    "id":"unresolved-thread","isResolved":false,
                    "comments":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"author":{"login":"coderabbitai"},"body":"A finding remains open."}]}
                }]}
            }}}}).to_string());
        }
        let output = command.output()?;
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.success(),
            case != "open-finding",
            "{case}: {error}"
        );
        if case == "open-finding" {
            assert!(error.contains("unresolved"), "{error}");
        }
    }
    Ok(())
}

#[test]
fn repository_pr_policy_accepts_carried_current_head_completion() -> Result<()> {
    for level in ["low", "medium", "high", "critical"] {
        for approval in [false, true] {
            let (mut fixture, reviewed_head, mut reviews) = reviewed_head_fixture(false)?;
            fixture.level = level;
            fixture.require_pr_review("owner/project")?;
            if approval {
                reviews
                    .as_array_mut()
                    .context("submitted review array")?
                    .push(serde_json::json!({
                        "id":2,"user":{"login":"coderabbitai[bot]"},"commit_id":fixture.head,
                        "state":"APPROVED","submitted_at":"2026-10-26T00:02:00Z","body":""
                    }));
            }
            let endpoint = format!(
                "repos/owner/project/compare/{reviewed_head}...{}?per_page=1&page=1",
                fixture.head
            );
            let mut command = fixture.command("check")?;
            command
                .args(["--pr", "17", "--final"])
                .env("GH_FIXTURE_REVIEWS", reviews.to_string())
                .env("GH_FIXTURE_STATUSES", serde_json::json!([{
                    "id":1,"creator":{"login":"coderabbitai[bot]"},"context":"CodeRabbit",
                    "state":"success","description":"Review completed","created_at":"2026-10-26T00:03:00Z"
                }]).to_string())
                .env(
                    "GH_FIXTURE_COMPARISONS",
                    format!("{endpoint}={}", serde_json::json!({
                        "base_commit":{"sha":reviewed_head},"behind_by":0,
                        "files":[{"filename":"body.md"}]
                    })),
                );
            let output = command.output()?;
            assert!(
                output.status.success(),
                "{level}, approval={approval}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let log = fixture.log()?;
            assert_eq!(mutations(&log), Vec::<String>::new(), "{log}");
            assert_eq!(log.contains(&endpoint), !approval, "{log}");
        }
    }
    Ok(())
}

#[test]
fn final_review_evidence_compares_reviewed_heads_and_preserves_thread_obligations() -> Result<()> {
    for ReviewComparisonCase {
        rebase,
        forward,
        reverse,
        unresolved,
        refusal,
    } in review_comparison_cases()
    {
        let (fixture, reviewed_head, reviews) = reviewed_head_fixture(rebase)?;
        let statuses = serde_json::json!([{
            "id":1,"creator":{"login":"coderabbitai[bot]"},"context":"CodeRabbit",
            "state":"success","description":"Review completed","created_at":"2026-10-26T00:01:00Z"
        }]);
        let forward_endpoint = format!(
            "repos/owner/project/compare/{reviewed_head}...{}?per_page=1&page=1",
            fixture.head
        );
        let reverse_endpoint = format!(
            "repos/owner/project/compare/{}...{reviewed_head}?per_page=1&page=1",
            fixture.head
        );
        let mut comparisons = format!(
            "{forward_endpoint}={}",
            serde_json::json!({
                "base_commit":{"sha":reviewed_head},"behind_by":u8::from(reverse.is_some()),"files":forward
            })
        );
        if let Some(files) = &reverse {
            write!(
                comparisons,
                "\n{reverse_endpoint}={}",
                serde_json::json!({
                    "base_commit":{"sha":fixture.head},"behind_by":1,"files":files
                })
            )?;
        }
        let mut command = fixture.command("check")?;
        command
            .args(["--pr", "17", "--final"])
            .env(
                "GH_FIXTURE_VIEW",
                serde_json::json!({
                    "title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":false,
                    "labels":[{"name":"review:critical"}]
                })
                .to_string(),
            )
            .env("GH_FIXTURE_REVIEWS", reviews.to_string())
            .env("GH_FIXTURE_STATUSES", statuses.to_string())
            .env("GH_FIXTURE_COMPARISONS", comparisons);
        if unresolved {
            command.env("GH_FIXTURE_GRAPHQL", serde_json::json!({"data":{"repository":{"pullRequest":{
                "headRefOid":fixture.head,"reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{
                    "id":"unresolved-bot-thread","isResolved":false,"isOutdated":true,
                    "comments":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"author":{"login":"coderabbitai"},"body":"A finding remains open."}]}
                }]}
            }}}}).to_string());
        }
        let output = command.output()?;
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.success(),
            refusal.is_none(),
            "rebase={rebase}, reverse={reverse:?}: {error}"
        );
        if let Some(refusal) = refusal {
            assert!(error.contains(refusal), "{error}");
        }
        let log = fixture.log()?;
        assert!(mutations(&log).is_empty(), "{log}");
        if !unresolved {
            assert!(log.contains(&forward_endpoint), "{log}");
            assert_eq!(log.contains(&reverse_endpoint), reverse.is_some(), "{log}");
            assert!(
                log.contains(&format!(
                    "git fetch --quiet https://github.com/owner/project.git {} {reviewed_head}",
                    fixture.base
                )),
                "{log}"
            );
        }
    }
    Ok(())
}

#[test]
fn body_input_changes_and_cleanup_cannot_change_checked_publication_bytes() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = fixture
        .command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature"])
        .env("GH_FIXTURE_REWRITE_FILE", &fixture.body)
        .output()?;
    assert!(output.status.success());
    assert_eq!(
        fs::read_to_string(&fixture.body)?,
        "changed after validation"
    );
    let log = fixture.log()?;
    assert!(log.contains(BODY));
    let lines: Vec<_> = log.lines().collect();
    let index = lines
        .iter()
        .position(|line| *line == "--body-file")
        .unwrap();
    assert!(!std::path::Path::new(lines[index + 1]).try_exists()?);
    Ok(())
}

#[test]
fn invalid_repository_missing_files_and_invalid_cli_never_start_gh() -> Result<()> {
    for repo in [
        "project",
        "https://github.com/owner/project",
        "owner/project/other",
        "../project",
        "owner/--help",
    ] {
        let fixture = Fixture::new(BODY)?;
        let output = fixture
            .command_for_repo("create", repo)?
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--head", "feature"])
            .output()?;
        assert!(!output.status.success());
        assert!(!fixture.log.try_exists()?);
    }
    let fixture = Fixture::new(BODY)?;
    fs::remove_file(&fixture.body)?;
    assert!(
        !fixture
            .document("create", "fix: preserve edits")?
            .status
            .success()
    );
    assert!(!fixture.log.try_exists()?);
    assert!(
        !fixture
            .command("ready")?
            .args(["--pr", "0"])
            .output()?
            .status
            .success()
    );
    assert!(!fixture.log.try_exists()?);
    Ok(())
}

/// Installs every shared skill except pull-request, and one skill another owner manages, into `skills`.
fn install_other_skills(
    source: &std::path::Path,
    skills: &std::path::Path,
) -> Result<skill_ops::Catalog> {
    use skill_ops as ops;
    fs::create_dir_all(skills)?;
    let mut catalog = ops::catalog(&source.join("home/dot_agents/skills"))?;
    catalog.skills.remove("pull-request");
    for skill in catalog.skills.values() {
        for relative in &skill.files {
            let destination = skills.join(relative);
            fs::create_dir_all(destination.parent().unwrap())?;
            fs::copy(
                source.join("home/dot_agents/skills").join(relative),
                destination,
            )?;
        }
    }
    fs::create_dir(skills.join("other-owned"))?;
    fs::write(
        skills.join("other-owned/SKILL.md"),
        "---\nname: other-owned\ndescription: Inspect an independent existing skill.\n---\n# Independent\nPreserve this skill.\n",
    )?;
    ops::catalog(skills)
}

fn apply_pr_skill(
    source: &std::path::Path,
    skills: &std::path::Path,
    paths: &[PathBuf],
) -> Result<()> {
    for path in paths {
        if let Ok(relative) = path.strip_prefix(source.join("home/dot_agents/skills/pull-request"))
        {
            let destination = skills.join("pull-request").join(relative);
            fs::create_dir_all(destination.parent().context("fixture skill parent")?)?;
            fs::write(destination, fs::read(path)?)?;
        } else {
            assert_eq!(
                *path,
                source.join("home/dot_claude/skills/symlink_pull-request")
            );
        }
    }
    Ok(())
}

#[test]
fn scoped_install_preserves_other_managed_skills_policy_and_history() -> Result<()> {
    use skill_ops as ops;
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let home = tempfile::tempdir()?;
    let skills = home.path().join(".agents/skills");
    let catalog = install_other_skills(source, &skills)?;
    let policy: ops::Policy =
        ops::read_json(&source.join("home/dot_config/skill-ops/policy.json"))?;
    ops::write_json(
        &home.path().join(".config/skill-ops/policy.json"),
        &policy,
        false,
    )?;
    let manifest = home.path().join(".config/skill-ops/approved.json");
    ops::write_json(
        &manifest,
        &ops::Approved {
            catalog_hash: ops::hash(&catalog)?,
            catalog,
            policy_hash: ops::hash(&policy)?,
            engine_hash: "existing-native-engine".into(),
            reviewed: std::collections::BTreeMap::default(),
        },
        false,
    )?;
    let history = home.path().join(".local/state/skill-ops/event.json");
    ops::write_json(&history, &serde_json::json!({"preserved":true}), false)?;
    let binary = home.path().join("built-binary");
    fs::write(&binary, "native executable fixture")?;
    pr_workflow::deploy(source, &binary, home.path(), |paths| {
        apply_pr_skill(source, &skills, paths)
    })?;
    let installed: ops::Approved = ops::read_json(&manifest)?;
    assert!(installed.catalog.skills.contains_key("other-owned"));
    assert!(installed.catalog.skills.contains_key("pull-request"));
    assert_eq!(installed.engine_hash, "existing-native-engine");
    assert!(installed.reviewed.is_empty());
    assert_eq!(installed.policy_hash, ops::hash(&policy)?);
    assert_eq!(
        ops::read_json::<serde_json::Value>(&history)?,
        serde_json::json!({"preserved":true})
    );
    assert_eq!(
        fs::read(
            home.path()
                .join(".local/bin")
                .join(format!("pr-workflow{}", std::env::consts::EXE_SUFFIX))
        )?,
        fs::read(&binary)?
    );
    pr_workflow::deploy(source, &binary, home.path(), |paths| {
        apply_pr_skill(source, &skills, paths)
    })?;
    assert_eq!(
        ops::read_json::<ops::Approved>(&manifest)?.catalog,
        installed.catalog
    );
    assert_eq!(
        ops::read_json::<serde_json::Value>(&history)?,
        serde_json::json!({"preserved":true})
    );
    let before = fs::read(&manifest)?;
    assert!(
        pr_workflow::deploy(source, &binary, home.path(), |_| anyhow::bail!(
            "injected apply failure"
        ))
        .is_err()
    );
    assert_eq!(fs::read(&manifest)?, before);
    fs::write(skills.join("other-owned/SKILL.md"), "changed locally")?;
    assert!(
        pr_workflow::deploy(source, &binary, home.path(), |_| panic!(
            "must not apply over unrelated changes"
        ))
        .is_err()
    );
    Ok(())
}

fn scoped_install_fixture() -> Result<(tempfile::TempDir, tempfile::TempDir, PathBuf)> {
    use skill_ops as ops;
    let source = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    for name in ["pull-request", "base-skill"] {
        let skill = source.path().join("home/dot_agents/skills").join(name);
        fs::create_dir_all(&skill)?;
        fs::write(
            skill.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: Inspect the fixture.\n---\n# Fixture\nPreserve the source.\n"
            ),
        )?;
        let alias = source.path().join("home/dot_claude/skills");
        fs::create_dir_all(&alias)?;
        fs::write(
            alias.join(format!("symlink_{name}")),
            format!("../../.agents/skills/{name}"),
        )?;
    }
    let policy = ops::Policy {
        schema: 1,
        review_every: 50,
        minimum_pair_sessions: 5,
        pair_percent: 80,
        max_entry_words: 1200,
        requirements: Vec::new(),
        bundles: std::collections::BTreeMap::default(),
    };
    ops::write_json(
        &source.path().join("home/dot_config/skill-ops/policy.json"),
        &policy,
        false,
    )?;
    ops::write_json(
        &home.path().join(".config/skill-ops/policy.json"),
        &policy,
        false,
    )?;
    let catalog = install_other_skills(source.path(), &home.path().join(".agents/skills"))?;
    let approved = ops::Approved {
        catalog_hash: ops::hash(&catalog)?,
        catalog,
        policy_hash: ops::hash(&policy)?,
        engine_hash: "existing-native-engine".into(),
        reviewed: [(
            "pull-request".into(),
            ops::Reviewed {
                revision: "prior-reviewed-revision".into(),
                size: false,
            },
        )]
        .into(),
    };
    ops::write_json(
        &home.path().join(".config/skill-ops/approved.json"),
        &approved,
        false,
    )?;
    let binary = source.path().join("built-binary");
    fs::write(&binary, "native executable fixture")?;
    Ok((source, home, binary))
}

#[test]
fn scoped_install_ignores_experimental_records_without_opt_in() -> Result<()> {
    use skill_ops as ops;
    let (source, home, binary) = scoped_install_fixture()?;
    let decisions = source.path().join(ops::DECISIONS);
    fs::create_dir_all(&decisions)?;
    fs::write(
        decisions.join("pull-request.json"),
        "invalid experimental record",
    )?;
    let manifest = home.path().join(".config/skill-ops/approved.json");
    let before = ops::read_approved(&manifest)?;
    assert!(!platform::incidents::enabled_at(home.path()));
    pr_workflow::deploy(source.path(), &binary, home.path(), |paths| {
        apply_pr_skill(source.path(), &home.path().join(".agents/skills"), paths)
    })?;
    let after = ops::read_approved(&manifest)?;
    assert!(after.catalog.skills.contains_key("pull-request"));
    assert_eq!(after.reviewed, before.reviewed);
    Ok(())
}

#[test]
fn scoped_install_preserves_current_unrelated_content_without_granting_review_credit() -> Result<()>
{
    use skill_ops as ops;
    let (source, home, binary) = scoped_install_fixture()?;
    let skills = home.path().join(".agents/skills");
    let manifest = home.path().join(".config/skill-ops/approved.json");
    let mut before = ops::read_approved(&manifest)?;
    before.reviewed.insert(
        "base-skill".into(),
        ops::Reviewed {
            revision: before.catalog.skills["base-skill"].revision.clone(),
            size: false,
        },
    );
    ops::write_json(&manifest, &before, true)?;
    let path = skills.join("base-skill/SKILL.md");
    let current = format!(
        "{}\nPreserve the user's existing additions.\n",
        fs::read_to_string(&path)?
    );
    fs::write(&path, &current)?;
    pr_workflow::deploy(source.path(), &binary, home.path(), |paths| {
        apply_pr_skill(source.path(), &skills, paths)
    })?;
    let after = ops::read_approved(&manifest)?;
    assert_eq!(fs::read_to_string(path)?, current);
    assert_eq!(after.reviewed, before.reviewed);
    assert_ne!(
        after.catalog.skills["base-skill"].revision,
        after.reviewed["base-skill"].revision
    );
    assert_eq!(after.policy_hash, before.policy_hash);
    assert!(!platform::incidents::enabled_at(home.path()));
    Ok(())
}

#[test]
fn scoped_install_refuses_unrelated_content_changed_during_application() -> Result<()> {
    let (source, home, binary) = scoped_install_fixture()?;
    let skills = home.path().join(".agents/skills");
    let manifest = home.path().join(".config/skill-ops/approved.json");
    let before = fs::read(&manifest)?;
    let error = pr_workflow::deploy(source.path(), &binary, home.path(), |paths| {
        apply_pr_skill(source.path(), &skills, paths)?;
        let path = skills.join("base-skill/SKILL.md");
        fs::write(
            &path,
            format!("{}\nA concurrent owner edit.\n", fs::read_to_string(&path)?),
        )?;
        Ok(())
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("changed during scoped installation"),
        "{error:#}"
    );
    assert_eq!(fs::read(manifest)?, before);
    Ok(())
}

#[test]
fn experimental_install_still_refuses_unreviewed_unrelated_drift() -> Result<()> {
    use skill_ops as ops;
    let (source, home, binary) = scoped_install_fixture()?;
    let catalog = ops::catalog(&source.path().join("home/dot_agents/skills"))?;
    for (name, skill) in &catalog.skills {
        ops::write_json(
            &source
                .path()
                .join(ops::DECISIONS)
                .join(format!("{name}.json")),
            &serde_json::json!({
                "revision": skill.revision,
                "outcome": "implemented",
                "reason": "The fixture binds an explicit reviewed source revision.",
                "evidence": [format!("home/dot_agents/skills/{name}/SKILL.md")],
                "revisit": null
            }),
            false,
        )?;
    }
    fs::write(
        home.path().join(platform::incidents::EXPERIMENTAL),
        rules::incident_rules::EXPERIMENTAL_OPT_IN,
    )?;
    let path = home.path().join(".agents/skills/base-skill/SKILL.md");
    fs::write(
        &path,
        format!(
            "{}\nUnreviewed owner content.\n",
            fs::read_to_string(&path)?
        ),
    )?;
    let manifest = home.path().join(".config/skill-ops/approved.json");
    let before = fs::read(&manifest)?;
    let error = pr_workflow::deploy(source.path(), &binary, home.path(), |_| {
        panic!("experimental installation must inspect unrelated drift before applying")
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unrelated installed managed skills have changed"),
        "{error:#}"
    );
    assert_eq!(fs::read(manifest)?, before);
    Ok(())
}

#[test]
fn scoped_install_requires_experimental_decisions_only_after_opt_in() -> Result<()> {
    let (source, home, binary) = scoped_install_fixture()?;
    fs::write(
        home.path().join(platform::incidents::EXPERIMENTAL),
        rules::incident_rules::EXPERIMENTAL_OPT_IN,
    )?;
    assert!(platform::incidents::enabled_at(home.path()));
    let manifest = home.path().join(".config/skill-ops/approved.json");
    let before = fs::read(&manifest)?;
    let error = pr_workflow::deploy(source.path(), &binary, home.path(), |_| {
        panic!("must not apply before experimental decision checks")
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("pull-request has no decision"),
        "{error:#}"
    );
    assert_eq!(fs::read(&manifest)?, before);
    fs::write(
        home.path().join(platform::incidents::DISABLED),
        "owner stop",
    )?;
    assert!(!platform::incidents::enabled_at(home.path()));
    pr_workflow::deploy(source.path(), &binary, home.path(), |paths| {
        apply_pr_skill(source.path(), &home.path().join(".agents/skills"), paths)
    })?;
    Ok(())
}

/// A body that doesn't close the issue gets a refusal naming the edit that closes it, never the unchanged command.
#[test]
fn a_body_without_the_closing_reference_names_the_edit_that_adds_it() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let create = |fixture: &Fixture| -> Result<Output> {
        Ok(fixture
            .personal_command("create")?
            .args([
                "--issue",
                "23",
                "--title",
                "fix: preserve edits",
                "--body-file",
            ])
            .arg(&fixture.body)
            .args(["--head", "feature"])
            .output()?)
    };
    let record = refusal(&create(&fixture)?);
    assert_eq!(record["rule"], "pr.body");
    let body = fixture.body.to_str().context("UTF-8 path")?;
    let quoted = platform::refusal::command(&[body]);
    let next = record["next"].as_str().unwrap();
    assert_eq!(
        next,
        format!(
            "printf '\\n\\nCloses #23\\n' >> {quoted} && pr-workflow create --repo 34dipity/project --issue 23 --title 'fix: preserve edits' --body-file {quoted} --head feature"
        )
    );
    let mut appended = fs::read_to_string(&fixture.body)?;
    appended.push_str("\n\nCloses #23\n");
    fs::write(&fixture.body, appended)?;
    let output = create(&fixture)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let fixture = Fixture::new(BODY)?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    let output = fixture
        .personal_command("ready")?
        .args(["--issue", "23", "--pr", "17"])
        .env("GH_FIXTURE_VIEW", view.to_string())
        .output()?;
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.body");
    assert_eq!(
        record["next"],
        "gh pr edit 17 --repo 34dipity/project --body-file <body-file>"
    );
    Ok(())
}

fn next_host_generation(root: &std::path::Path) -> Result<u64> {
    let count: u64 = git(root, &["rev-list", "--count", dotfiles::hosts::NOTES])?.parse()?;
    dotfiles::hosts_rules::next_generation(count).context("fixture generation")
}

#[test]
fn ready_requires_a_passing_note_for_every_os_family_in_the_ci_matrix() -> Result<()> {
    use dotfiles::hosts::Stage::{Code, Real};

    let mut fixture = Fixture::new(BODY)?;
    let root = fixture.directory.path().to_path_buf();
    fs::create_dir_all(root.join(".github/workflows"))?;
    fs::create_dir_all(root.join("crates/dotfiles"))?;
    fs::write(root.join(".chezmoiroot"), "home\n")?;
    fs::write(
        root.join("crates/dotfiles/Cargo.toml"),
        "[package]\nname = 'dotfiles'\n",
    )?;
    fs::write(
        root.join(".github/workflows/ci.yml"),
        "on: pull_request\njobs:\n  test:\n    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n    runs-on: ${{ matrix.os }}\n    steps: []\n",
    )?;
    git(&root, &["add", ".github", ".chezmoiroot", "crates"])?;
    git(&root, &["commit", "--quiet", "-m", "ci"])?;
    fixture.head = git(&root, &["rev-parse", "HEAD"])?;
    let tree = git(&root, &["rev-parse", "HEAD^{tree}"])?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    let ready = || -> Result<Output> {
        Ok(fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?)
    };
    let note = |os: &str, stage: Option<dotfiles::hosts::Stage>, status: i32| -> Result<()> {
        let record = dotfiles::hosts::Note {
            host: "fixture".to_owned(),
            os: os.to_owned(),
            tree: tree.clone(),
            status,
            gate: dotfiles::hosts::DEFAULT_GATE.to_owned(),
            stage,
            applied: None,
            inputs: stage.map(|stage| {
                let index = match stage {
                    Code => 0,
                    Real => 1,
                };
                dotfiles::hosts::input_hashes(&root, "HEAD", dotfiles::hosts::DEFAULT_GATE).unwrap()
                    [index]
                    .clone()
            }),
            generation: stage.map(|_| next_host_generation(&root)).transpose()?,
            reused: None,
            workspace: None,
            capture: None,
        };
        git(
            &root,
            &[
                "notes",
                "--ref",
                "refs/notes/hosts",
                "append",
                "-m",
                &serde_json::to_string(&record)?,
                "HEAD",
            ],
        )?;
        Ok(())
    };
    for (os, stage, status, refusal) in [
        (None, None, 0, "no linux gate result"),
        (Some("linux"), None, 0, "no linux gate result"),
        (Some("linux"), Some(Code), 0, "no linux gate result"),
        (Some("linux"), Some(Real), 0, "no windows gate result"),
        (Some("windows"), Some(Code), 0, "no windows gate result"),
        (Some("windows"), Some(Real), 1, "the windows gate failed"),
    ] {
        if let Some(os) = os {
            note(os, stage, status)?;
        }
        let output = ready()?;
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(refusal) && error.contains("hosts check"),
            "{error}"
        );
        assert!(!fixture.log()?.contains("\nready\n"));
    }
    note("windows", Some(Real), 0)?;
    let output = ready()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("\nready\n"));
    Ok(())
}

#[test]
fn ready_uses_project_checks_without_requiring_owner_verification_metadata() -> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    let root = fixture.directory.path().to_path_buf();
    fs::create_dir_all(root.join("src"))?;
    fs::write(
        root.join("src/lib.rs"),
        "pub fn parse(text: &str) -> bool {\n    text.is_empty()\n}\n",
    )?;
    git(&root, &["add", "src"])?;
    git(&root, &["commit", "--quiet", "-m", "parser"])?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    let ready = |fixture: &Fixture| -> Result<Output> {
        Ok(fixture
            .command("ready")?
            .args(["--pr", "17"])
            .env("GH_FIXTURE_HEAD", &fixture.head)
            .env("GH_FIXTURE_VIEW", view.to_string())
            .output()?)
    };
    fixture.head = git(&root, &["rev-parse", "HEAD"])?;
    let output = ready(&fixture)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.log()?.contains("\nready\n"));
    Ok(())
}

#[test]
fn ready_retains_adr_content_without_optional_verification_metadata() -> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    let root = fixture.directory.path();
    git(root, &["config", "prose.standard", "true"])?;
    fs::create_dir_all(root.join("docs/adr"))?;
    fs::write(
        root.join("docs/adr/bound-the-queue.md"),
        "Detail.\n".repeat(201),
    )?;
    git(root, &["add", "docs/adr"])?;
    git(root, &["commit", "--quiet", "-m", "change the decision"])?;
    fixture.head = git(root, &["rev-parse", "HEAD"])?;
    let view = serde_json::json!({"title":"fix: preserve edits","body":BODY,"state":"OPEN","isDraft":true});
    let output = fixture
        .command("ready")?
        .args(["--pr", "17"])
        .env("GH_FIXTURE_HEAD", &fixture.head)
        .env("GH_FIXTURE_VIEW", view.to_string())
        .output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(error.contains("ADR.WordBudget"), "{error}");
    assert!(!fixture.log()?.contains("\nready\n"));
    Ok(())
}

const PASSING: &str = r#"[{"status":"COMPLETED","conclusion":"SUCCESS"}]"#;
const FAILING: &str = r#"[{"status":"COMPLETED","conclusion":"FAILURE"}]"#;

#[test]
fn the_owner_can_ready_and_merge_a_bot_pull_request() -> Result<()> {
    let body = format!("{BODY}\nCloses #23.\n");
    let fixture = Fixture::new(&body)?;
    let views = [
        (true, "DRAFT"),
        (true, "DRAFT"),
        (false, "CLEAN"),
        (false, "CLEAN"),
        (false, "MERGED"),
    ]
    .into_iter()
    .map(|(draft, state)| -> Result<String> {
        let original = read(17, &fixture.head, draft, &body, PASSING, state);
        let (_, encoded) = original.split_once('=').context("fixture view")?;
        let mut view: serde_json::Value = serde_json::from_str(encoded)?;
        view.as_object_mut().context("fixture object")?.extend(
            serde_json::json!({
                "author":{"login":"app/renovate","is_bot":true},
                "headRefName":"feature","headRepository":{"name":"project"},
                "headRepositoryOwner":{"login":"34dipity"},"isCrossRepository":false
            })
            .as_object()
            .context("bot fixture")?
            .clone(),
        );
        Ok(format!("17={view}"))
    })
    .collect::<Result<Vec<_>>>()?
    .join("\n");
    let output = fixture
        .personal_command("merge")?
        .args(["--pr", "17", "--interval", "0"])
        .env("GH_FIXTURE_VIEWS", views)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    assert_eq!(mutations(&log), ["ready", "merge"]);
    assert!(!log.contains("users/app/renovate/ssh_signing_keys"));
    assert!(log.contains(&format!("\n--match-head-commit\n{}\n", fixture.head)));
    Ok(())
}

/// One read of a PR for `GH_FIXTURE_VIEWS`.
/// `merge` holds the merge state of GitHub, or `MERGED` for a merged PR.
fn read(number: u64, head: &str, draft: bool, body: &str, checks: &str, merge: &str) -> String {
    let checks: serde_json::Value = serde_json::from_str(checks).unwrap();
    format!(
        "{number}={}",
        serde_json::json!({
            "title":"fix: preserve edits","body":body,
            "state":if merge == "MERGED" {"MERGED"} else {"OPEN"},"isDraft":draft,
            "headRefOid":head,"baseRefName":if number == 17 {"parent"} else {"main"},
            "mergeable":if merge == "DIRTY" {"CONFLICTING"} else {"MERGEABLE"},
            "mergeStateStatus":merge,"statusCheckRollup":checks,
            "closingIssuesReferences":[{"number":23}]
        })
    )
}

/// The PR mutations the log records, in order.
fn mutations(log: &str) -> Vec<String> {
    log.split("invocation\n")
        .filter_map(|call| {
            let words: Vec<&str> = call.lines().collect();
            (words.first() == Some(&"pr")
                && words
                    .get(1)
                    .is_some_and(|word| ["update-branch", "edit", "ready", "merge"].contains(word)))
            .then(|| words[1].to_owned())
        })
        .collect()
}

#[test]
fn independent_prs_merge_in_order_through_update_checks_ready_and_the_verified_head() -> Result<()>
{
    // Ready and merge accept a live body written before the diagram rule.
    let undrawn = BODY.replace(&format!("{DIAGRAM}\n\n"), "");
    assert_ne!(undrawn, BODY);
    let closed = format!("{undrawn}\nCloses #23.\n");
    let fixture = Fixture::new(BODY)?;
    // The updated head sits in this checkout, so `ready` can read its OS family evidence.
    // Its tree runs no CI.
    let new = fixture.head.as_str();
    let old = fixture.sibling_head("prior fixture head")?;
    let other = fixture.sibling_head("second fixture PR head")?;
    let records = fixture.assessment_records(
        fixture.directory.path(),
        "34dipity/project",
        &[
            (new, "origin/main"),
            (&old, "origin/main"),
            (&other, "origin/main"),
        ],
    )?;
    let views = [
        read(17, &old, true, &closed, PASSING, "DRAFT"),
        read(17, new, true, &closed, "[]", "DRAFT"),
        read(17, new, true, &closed, PASSING, "DRAFT"),
        read(17, new, true, &closed, PASSING, "DRAFT"),
        read(17, new, false, &closed, PASSING, "UNKNOWN"),
        read(17, new, false, &closed, PASSING, "CLEAN"),
        read(17, new, false, &closed, PASSING, "MERGED"),
        read(18, &other, false, &closed, PASSING, "CLEAN"),
        read(18, &other, false, &closed, PASSING, "MERGED"),
    ]
    .join("\n");
    let output = fixture
        .personal_command("merge")?
        .args(["--pr", "17", "--pr", "18", "--interval", "0"])
        .env("GH_FIXTURE_LIST", r#"[{"number":17,"headRefName":"feature","baseRefName":"main"},{"number":18,"headRefName":"second","baseRefName":"main"},{"number":30,"headRefName":"unrelated","baseRefName":"main"}]"#)
        .env("GH_FIXTURE_VIEWS", views)
        .env("GH_FIXTURE_ASSESSMENTS", records)
        .env("GH_FIXTURE_BEHIND", &old)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture.log()?;
    assert_eq!(
        mutations(&log),
        ["update-branch", "ready", "merge", "merge"]
    );
    assert!(log.contains("\nupdate-branch\n--repo\n34dipity/project\n17\n"));
    assert!(log.contains(&format!(
        "\nmerge\n--repo\n34dipity/project\n17\n--squash\n--match-head-commit\n{new}\n"
    )));
    assert!(log.contains(&format!(
        "\nmerge\n--repo\n34dipity/project\n18\n--squash\n--match-head-commit\n{other}\n"
    )));
    Ok(())
}

#[test]
fn merge_sends_a_stack_member_to_stack_merge_before_any_github_mutation() -> Result<()> {
    let list = r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"},{"number":30,"headRefName":"unrelated","baseRefName":"main"}]"#;
    let body = format!("{BODY}\nCloses #23.\n");
    for (pr, relation) in [(17, "parent #5 (parent)"), (5, "child #17 (topic)")] {
        let fixture = Fixture::new(BODY)?;
        let head = fixture.head.as_str();
        let records = fixture.assessment_records(
            fixture.directory.path(),
            "34dipity/project",
            &[(head, "origin/main")],
        )?;
        // GitHub refuses the synchronous merge of a stack member, as the injected failure stands for.
        let output = fixture
            .personal_command("merge")?
            .args(["--pr", &pr.to_string(), "--interval", "0"])
            .env("GH_FIXTURE_LIST", list)
            .env(
                "GH_FIXTURE_VIEWS",
                read(pr, head, false, &body, PASSING, "CLEAN"),
            )
            .env("GH_FIXTURE_ASSESSMENTS", records)
            .env("GH_FIXTURE_FAILURE", "merge")
            .output()?;
        let refused = refusal(&output);
        assert_eq!(refused["rule"], "pr.stack", "#{pr}: {refused}");
        assert_eq!(
            refused["next"],
            format!("pr-workflow stack merge --repo 34dipity/project --pr {pr}")
        );
        assert!(
            refused["evidence"].to_string().contains(relation),
            "#{pr}: {refused}"
        );
        let log = fixture.log()?;
        assert_eq!(mutations(&log), Vec::<String>::new(), "#{pr}");
        assert!(!log.contains("merge-async"), "#{pr}");
    }
    Ok(())
}

#[test]
fn merge_carries_the_signed_assessment_after_an_update_only_when_the_diff_matches() -> Result<()> {
    for changed in [false, true] {
        let fixture = Fixture::new(BODY)?;
        let mut command = fixture.personal_command("merge")?;
        let old = &fixture.head;
        let new = if changed {
            fs::write(
                fixture.directory.path().join("body.md"),
                "A different change.\n",
            )?;
            git(fixture.directory.path(), &["add", "body.md"])?;
            git(fixture.directory.path(), &["commit", "-qm", "changed diff"])?;
            git(fixture.directory.path(), &["rev-parse", "HEAD"])?
        } else {
            fixture.sibling_head("updated head")?
        };
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let output = command
            .args(["--pr", "17", "--interval", "0"])
            .env("GH_FIXTURE_BEHIND", old)
            .env(
                "GH_FIXTURE_VIEWS",
                [
                    read(17, old, false, &body, PASSING, "BEHIND"),
                    read(17, &new, false, &body, PASSING, "CLEAN"),
                    read(17, &new, false, &body, PASSING, "MERGED"),
                ]
                .join("\n"),
            )
            .output()?;
        let log = fixture.log()?;
        if changed {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(mutations(&log), ["update-branch", "merge"]);
            assert!(log.contains(&format!("--match-head-commit\n{new}\n")));
            let directory = fixture
                .directory
                .path()
                .join(".local/state/pr-workflow/assessments/34dipity__project");
            assert!(
                !fs::read_dir(directory)?
                    .filter_map(Result::ok)
                    .any(|entry| { entry.file_name().to_string_lossy().starts_with(&new) })
            );
        } else {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let directory = fixture
                .directory
                .path()
                .join(".local/state/pr-workflow/assessments/34dipity__project");
            let carried = fs::read_dir(directory)?
                .filter_map(Result::ok)
                .find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(&format!("{new}-"))
                })
                .context("the updated head needs its own signed assessment")?;
            let packet: serde_json::Value = serde_json::from_slice(&fs::read(carried.path())?)?;
            let raw = packet["raw"].as_str().context("signed raw commit")?;
            assert!(raw.contains(&format!("parent {new}\n")));
            let statement: serde_json::Value =
                serde_json::from_str(raw.split_once("\n\n").context("signed payload")?.1)?;
            assert_eq!(statement["binding"]["head"], new);
            assert_eq!(statement["signer"], "34dipity");
        }
    }
    Ok(())
}

/// How the head of PR 17 changes after `gh pr update-branch`.
#[derive(Clone, Copy, Debug)]
enum HeadUpdate {
    /// An update merge of a base that adds another file.
    OtherFile,
    /// An update merge of a base that edits a region of the shared file outside the PR hunk's context.
    DistantRegion,
    /// An update merge of a base that edits a line inside the PR hunk's context.
    HunkContext,
    /// A plain commit with the same tree on top of the local branch.
    PlainCommit,
}

/// One read of PR 17 with the head source fields that `gh pr view` returns.
fn sourced_read(head: &str, body: &str, merge: &str) -> String {
    format!(
        "17={}",
        serde_json::json!({
            "title":"fix: preserve edits","body":body,
            "state":if merge == "MERGED" {"MERGED"} else {"OPEN"},"isDraft":false,
            "headRefOid":head,"baseRefName":"main",
            "mergeable":"MERGEABLE","mergeStateStatus":merge,
            "statusCheckRollup":serde_json::from_str::<serde_json::Value>(PASSING).unwrap(),
            "closingIssuesReferences":[{"number":23}],
            "headRefName":"feature","headRepository":{"name":"project"},
            "headRepositoryOwner":{"login":"34dipity"},"isCrossRepository":false
        })
    )
}

/// Commits `file` with `contents` on the checked-out branch and returns the new commit.
fn commit_file(
    root: &std::path::Path,
    file: &str,
    contents: &str,
    message: &str,
) -> Result<String> {
    fs::write(root.join(file), contents)?;
    git(root, &["add", file])?;
    git(root, &["commit", "--quiet", "-m", message])?;
    git(root, &["rev-parse", "HEAD"])
}

/// Twenty numbered lines with the listed lines replaced.
fn numbered(replaced: &[(usize, &str)]) -> String {
    (1..=20)
        .map(|number| {
            replaced
                .iter()
                .find(|(line, _)| *line == number)
                .map_or_else(
                    || format!("line {number}\n"),
                    |(_, text)| format!("{text}\n"),
                )
        })
        .collect()
}

/// The commits of PR 17 around one update: its base, the local branch head, the base GitHub merges in, and the live head.
struct UpdatedHistory {
    base: String,
    local: String,
    advanced: String,
    head: String,
}

impl UpdatedHistory {
    /// Commits a twenty-line file on the base, edits its line 15 on `feature`, and builds the live head that `update` describes.
    /// `feature` stays checked out at the edit.
    fn new(fixture: &Fixture, update: HeadUpdate) -> Result<Self> {
        let root = fixture.directory.path();
        git(
            root,
            &["checkout", "--quiet", "-B", "feature", &fixture.base],
        )?;
        let base = commit_file(root, "shared.txt", &numbered(&[]), "shared base")?;
        let edited = [(15, "line 15 from the pull request")];
        let local = commit_file(root, "shared.txt", &numbered(&edited), "pull request edit")?;
        git(root, &["checkout", "--quiet", "-b", "trunk", &base])?;
        let advanced = match update {
            HeadUpdate::PlainCommit => None,
            HeadUpdate::OtherFile => Some(commit_file(root, "other.txt", "Other.\n", "other")?),
            HeadUpdate::DistantRegion => {
                // The inserted line moves the PR hunk down by one line.
                let text = numbered(&[(3, "line 3 from main\nline 3a from main")]);
                Some(commit_file(root, "shared.txt", &text, "distant main edit")?)
            }
            HeadUpdate::HunkContext => {
                let text = numbered(&[(12, "line 12 from main")]);
                Some(commit_file(root, "shared.txt", &text, "nearby main edit")?)
            }
        };
        git(root, &["checkout", "--quiet", "feature"])?;
        let (advanced, head) = if let Some(advanced) = advanced {
            let tree = git(root, &["merge-tree", "--write-tree", &local, &advanced])?;
            let message = "Merge branch 'main' into feature";
            let arguments = [
                "commit-tree",
                &tree,
                "-p",
                &local,
                "-p",
                &advanced,
                "-m",
                message,
            ];
            let head = git(root, &arguments)?;
            (advanced, head)
        } else {
            let tree = git(root, &["rev-parse", &format!("{local}^{{tree}}")])?;
            let head = git(root, &["commit-tree", &tree, "-p", &local, "-m", "plain"])?;
            (base.clone(), head)
        };
        Ok(Self {
            base,
            local,
            advanced,
            head,
        })
    }
}

#[test]
fn merge_carries_the_assessment_through_an_update_merge_that_keeps_the_hunks() -> Result<()> {
    for update in [
        HeadUpdate::DistantRegion,
        HeadUpdate::OtherFile,
        HeadUpdate::HunkContext,
        HeadUpdate::PlainCommit,
    ] {
        let fixture = Fixture::new(BODY)?;
        let root = fixture.directory.path();
        let UpdatedHistory {
            base,
            local,
            advanced,
            head,
        } = UpdatedHistory::new(&fixture, update)?;
        let mut command = fixture.personal_command("merge")?;
        fixture.assessment(root, "34dipity/project", &base, &local)?;
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let output = command
            .args(["--pr", "17", "--interval", "0"])
            .env("GH_FIXTURE_BEHIND", &local)
            .env(
                "GH_FIXTURE_BASES",
                format!("{local}={base}\n{head}={advanced}"),
            )
            .env(
                "GH_FIXTURE_VIEWS",
                [
                    sourced_read(&local, &body, "BEHIND"),
                    sourced_read(&head, &body, "CLEAN"),
                    sourced_read(&head, &body, "MERGED"),
                ]
                .join("\n"),
            )
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let log = fixture.log().unwrap_or_default();
        assert!(!log.is_empty(), "{update:?}: {stderr}");
        assert_eq!(git(root, &["rev-parse", "refs/heads/feature"])?, local);
        match update {
            HeadUpdate::OtherFile | HeadUpdate::DistantRegion => {
                assert!(output.status.success(), "{update:?}: {stderr}");
                assert_eq!(mutations(&log), ["update-branch", "merge"], "{update:?}");
                assert!(log.contains(&format!("--match-head-commit\n{head}\n")));
                let directory = root.join(".local/state/pr-workflow/assessments/34dipity__project");
                let carried = fs::read_dir(directory)?
                    .filter_map(Result::ok)
                    .find(|entry| entry.file_name().to_string_lossy().starts_with(&head))
                    .context("the updated head needs its own signed assessment")?;
                let packet: serde_json::Value = serde_json::from_slice(&fs::read(carried.path())?)?;
                let raw = packet["raw"].as_str().context("signed raw commit")?;
                let statement: serde_json::Value =
                    serde_json::from_str(raw.split_once("\n\n").context("signed payload")?.1)?;
                assert_eq!(statement["binding"]["head"], head.as_str());
                assert_eq!(statement["binding"]["base"], advanced.as_str());
            }
            HeadUpdate::HunkContext => {
                assert!(output.status.success(), "{update:?}: {stderr}");
                assert_eq!(mutations(&log), ["update-branch", "merge"], "{update:?}");
                assert!(log.contains(&format!("--match-head-commit\n{head}\n")));
                let directory = root.join(".local/state/pr-workflow/assessments/34dipity__project");
                assert!(
                    !fs::read_dir(directory)?
                        .filter_map(Result::ok)
                        .any(|entry| { entry.file_name().to_string_lossy().starts_with(&head) })
                );
            }
            HeadUpdate::PlainCommit => {
                assert!(!output.status.success(), "{update:?}");
                assert_eq!(mutations(&log), ["update-branch"], "{update:?}");
                assert!(stderr.contains(r#""rule":"pr.source""#), "{stderr}");
                assert!(
                    stderr.contains(&format!(
                        "the PR head {head} is neither the local branch feature at {local}"
                    )),
                    "{stderr}"
                );
                assert!(
                    stderr.contains(&format!(
                        "the update merge moved the PR head from {local} to {head}"
                    )),
                    "{stderr}"
                );
                assert!(
                    stderr.contains(&format!(r#""next":"git log --oneline {local}..{head}""#)),
                    "{stderr}"
                );
            }
        }
    }
    Ok(())
}

/// A checkout that holds `feature` while its worktree sits on another branch still carries the assessment through the update merge.
/// A checkout without `feature` refuses before the update merge, because it has no local source to compare the head with.
#[test]
fn merge_refuses_before_the_update_merge_in_a_checkout_without_the_pr_branch() -> Result<()> {
    for holds in [true, false] {
        let fixture = Fixture::new(BODY)?;
        let root = fixture.directory.path();
        let UpdatedHistory {
            base,
            local,
            advanced,
            head,
        } = UpdatedHistory::new(&fixture, HeadUpdate::OtherFile)?;
        let mut command = fixture.personal_command("merge")?;
        fixture.assessment(root, "34dipity/project", &base, &local)?;
        git(root, &["checkout", "--quiet", "trunk"])?;
        if !holds {
            // The guarded Git refuses branch deletion, so a rename stands in for a clone that never had the branch.
            git(root, &["branch", "--quiet", "-m", "feature", "parked"])?;
        }
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let output = command
            .args(["--pr", "17", "--interval", "0"])
            .env("GH_FIXTURE_BEHIND", &local)
            .env(
                "GH_FIXTURE_BASES",
                format!("{local}={base}\n{head}={advanced}"),
            )
            .env(
                "GH_FIXTURE_VIEWS",
                [
                    sourced_read(&local, &body, "BEHIND"),
                    sourced_read(&head, &body, "CLEAN"),
                    sourced_read(&head, &body, "MERGED"),
                ]
                .join("\n"),
            )
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let log = fixture.log().unwrap_or_default();
        if holds {
            assert!(output.status.success(), "{stderr}");
            assert_eq!(mutations(&log), ["update-branch", "merge"]);
            assert!(log.contains(&format!("--match-head-commit\n{head}\n")));
        } else {
            assert!(!output.status.success());
            assert!(mutations(&log).is_empty(), "{log}");
            assert!(stderr.contains(r#""rule":"pr.source""#), "{stderr}");
            assert!(stderr.contains("no local branch feature"), "{stderr}");
            assert!(stderr.contains(&local), "{stderr}");
            assert!(stderr.contains(r#""next":"git worktree list""#), "{stderr}");
        }
    }
    Ok(())
}

#[test]
fn merge_waits_for_running_and_missing_required_checks_before_ready() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
    let views = [
        read(17, &fixture.head, true, &body, PASSING, "DRAFT"),
        read(
            17,
            &fixture.head,
            true,
            &body,
            r#"[{"name":"required","status":"IN_PROGRESS","conclusion":null}]"#,
            "DRAFT",
        ),
        read(
            17,
            &fixture.head,
            true,
            &body,
            r#"[{"name":"required","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            "DRAFT",
        ),
        read(
            17,
            &fixture.head,
            true,
            &body,
            r#"[{"name":"required","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            "DRAFT",
        ),
        read(
            17,
            &fixture.head,
            false,
            &body,
            r#"[{"name":"required","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            "CLEAN",
        ),
        read(
            17,
            &fixture.head,
            false,
            &body,
            r#"[{"name":"required","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
            "CLEAN",
        ),
        read(17, &fixture.head, false, &body, PASSING, "MERGED"),
    ]
    .join("\n");
    let output = fixture.personal_command("merge")?
        .args(["--pr", "17", "--interval", "0"])
        .env("GH_FIXTURE_RULES", r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"required"}]}}]"#)
        .env("GH_FIXTURE_VIEWS", views).output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(mutations(&fixture.log()?), ["ready", "merge"]);
    Ok(())
}

#[test]
fn merge_fetches_the_updated_head_and_base_before_checking_signed_evidence() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let mut command = fixture.personal_command("merge")?;
    let root = fixture.directory.path();
    let remote = fixture.context_home.path().join("remote.git");
    git(
        fixture.context_home.path(),
        &[
            "init",
            "--bare",
            "--quiet",
            remote.to_str().context("remote path")?,
        ],
    )?;
    git(
        root,
        &[
            "push",
            "--quiet",
            remote.to_str().context("remote path")?,
            &format!("{}:refs/heads/main", fixture.base),
            "HEAD:refs/heads/feature",
        ],
    )?;
    git(
        fixture.context_home.path(),
        &[
            "clone",
            "--quiet",
            "--branch",
            "main",
            remote.to_str().context("remote path")?,
            "producer",
        ],
    )?;
    let producer = fixture.context_home.path().join("producer");
    git(&producer, &["config", "user.name", "Fixture"])?;
    git(&producer, &["config", "user.email", "fixture@example.com"])?;
    fs::write(producer.join("base.txt"), "Updated base.\n")?;
    git(&producer, &["add", "base.txt"])?;
    git(&producer, &["commit", "-qm", "base update"])?;
    let base = git(&producer, &["rev-parse", "HEAD"])?;
    git(&producer, &["checkout", "-qb", "feature", "origin/feature"])?;
    git(&producer, &["merge", "--no-edit", "main"])?;
    let head = git(&producer, &["rev-parse", "HEAD"])?;
    git(&producer, &["push", "--quiet", "origin", "main", "feature"])?;
    let absent = fixture_git::command("git", &root.join("gitconfig"))
        .current_dir(root)
        .args(["cat-file", "-e", &head])
        .output()?;
    assert!(!absent.status.success());
    let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
    let output = command
        .args(["--pr", "17", "--interval", "0"])
        .env("PWF_FIXTURE_FETCH_CHECKOUT", root)
        .env("PWF_FIXTURE_FETCH_BARE", &remote)
        .env("GH_FIXTURE_BEHIND", &fixture.head)
        .env(
            "GH_FIXTURE_BASES",
            format!("{}={}\n{head}={base}", fixture.head, fixture.base),
        )
        .env(
            "GH_FIXTURE_VIEWS",
            [
                read(17, &fixture.head, false, &body, PASSING, "BEHIND"),
                read(17, &head, false, &body, PASSING, "CLEAN"),
                read(17, &head, false, &body, PASSING, "MERGED"),
            ]
            .join("\n"),
        )
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        git(root, &["rev-parse", &format!("{head}^{{commit}}")])?,
        head
    );
    assert_eq!(
        git(root, &["rev-parse", &format!("{base}^{{commit}}")])?,
        base
    );
    Ok(())
}

#[test]
fn merge_queue_waits_without_updating_or_resubmitting_and_reports_each_outcome() -> Result<()> {
    for outcome in ["merged", "ejected", "timed_out", "head_changed"] {
        let fixture = Fixture::new(BODY)?;
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let other = fixture.sibling_head("unverified pushed head")?;
        let queued = queue_read(17, &fixture.head, "OPEN", true);
        let final_read = match outcome {
            "merged" => queue_read(17, &fixture.head, "MERGED", false),
            "ejected" => queue_read(17, &fixture.head, "OPEN", false),
            "head_changed" => queue_read(17, &other, "OPEN", true),
            _ => queued.clone(),
        };
        let output = fixture
            .personal_command("merge")?
            .args([
                "--pr",
                "17",
                "--interval",
                "0",
                "--timeout",
                if outcome == "timed_out" { "0" } else { "1" },
            ])
            .env("GH_FIXTURE_RULES", r#"[{"type":"merge_queue"}]"#)
            .env("GH_FIXTURE_BEHIND", &fixture.head)
            .env(
                "GH_FIXTURE_VIEWS",
                read(17, &fixture.head, false, &body, PASSING, "BEHIND"),
            )
            .env("GH_FIXTURE_QUEUE", [queued, final_read].join("\n"))
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.success(),
            outcome == "merged",
            "{outcome}: {stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout.contains(&format!("\"outcome\":\"{outcome}\"")),
            "{stdout}"
        );
        let log = fixture.log()?;
        assert_eq!(log.matches("\n--method\nPUT\n").count(), 1, "{log}");
        assert!(
            log.contains(&format!("\"sha\":\"{}\"", fixture.head)),
            "{log}"
        );
        assert!(log.contains("\"merge_action\":\"merge_queue\""), "{log}");
        assert!(mutations(&log).is_empty(), "{log}");
    }
    Ok(())
}

fn queue_read(pr: u64, head: &str, state: &str, queued: bool) -> String {
    format!(
        "{pr}={}",
        serde_json::json!({"data":{"repository":{"pullRequest":{
            "state":state,"headRefOid":head,"mergeQueueEntry":if queued {serde_json::json!({"id":"entry"})} else {serde_json::Value::Null}
        }}}})
    )
}

#[test]
fn merge_polls_a_pending_async_request_and_refuses_an_unbound_request() -> Result<()> {
    for bound in [true, false] {
        let fixture = Fixture::new(BODY)?;
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let output = fixture.personal_command("merge")?
            .args(["--pr", "17", "--interval", "0"])
            .env("GH_FIXTURE_RULES", r#"[{"type":"merge_queue"}]"#)
            .env("GH_FIXTURE_VIEWS", read(17, &fixture.head, false, &body, PASSING, "BLOCKED"))
            .env("GH_FIXTURE_ASYNC", serde_json::json!({"status":"pending","details":{"message":"pending","uuid":"request-1","merge_action":"merge_queue","expected_head_sha":if bound {fixture.head.as_str()} else {"unverified"}}}).to_string())
            .env("GH_FIXTURE_ASYNC_HEADERS", "HTTP/2.0 202 Accepted\nX-Ratelimit-Remaining: 4990\nX-Ratelimit-Reset: 1800000000\nX-Ratelimit-Resource: core")
            .env("GH_FIXTURE_QUEUE", queue_read(17, &fixture.head, "MERGED", false)).output()?;
        assert_eq!(
            output.status.success(),
            bound,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fixture.log()?;
        assert_eq!(log.matches("\n--method\nPUT\n").count(), 1);
        assert_eq!(log.contains("/merge-async/request-1"), bound);
    }
    Ok(())
}

#[test]
fn a_merge_stops_with_a_structured_refusal_and_merges_nothing() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");
    for (checks, merge, body, timeout, rule) in [
        (FAILING, "BLOCKED", closed.as_str(), "120", "pr.checks"),
        (PASSING, "DIRTY", closed.as_str(), "120", "pr.conflict"),
        (PASSING, "CLEAN", closed.as_str(), "120", "pr.review"),
        ("[]", "BLOCKED", closed.as_str(), "0", "pr.timeout"),
        ("[]", "BLOCKED", closed.as_str(), "120", "pr.checks-absent"),
    ] {
        let mut fixture = Fixture::new(BODY)?;
        if rule == "pr.review" {
            fixture.level = "critical";
            fixture.reviewed = false;
        }
        let view = read(17, &fixture.head, false, body, checks, merge);
        let mut command = fixture.personal_command("merge")?;
        command
            .args(["--pr", "17", "--interval", "0", "--timeout", timeout])
            .env("GH_FIXTURE_VIEWS", view);
        if rule == "pr.checks-absent" {
            command.env(
                "GH_FIXTURE_WORKFLOWS",
                r#"{"data":{"repository":{"object":null}}}"#,
            );
        }
        let output = command.output()?;
        assert_eq!(
            refusal(&output)["rule"],
            rule,
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(mutations(&fixture.log()?).is_empty(), "{rule}");
        assert_eq!(
            fixture.log()?.contains("workflows-read"),
            checks == "[]",
            "only an empty report reads the head's workflows: {rule}"
        );
    }
    Ok(())
}

/// Runs Git in `directory` with an isolated configuration, so no hook or signing of the caller applies.
fn scoped_git(directory: &std::path::Path, scope: &std::path::Path, arguments: &[&str]) -> String {
    let output = fixture_git::command("git", &scope.join("gitconfig"))
        .current_dir(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A checkout with shared commits, conflicting edits, clean overlapping edits, and disjoint paths.
fn branches(scope: &std::path::Path) -> Result<PathBuf> {
    fs::write(
        scope.join("gitconfig"),
        "[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n",
    )?;
    scoped_git(scope, scope, &["init", "-q", "--bare", "remote.git"]);
    scoped_git(scope, scope, &["init", "-q", "-b", "main", "checkout"]);
    let checkout = scope.join("checkout");
    let commit = |branch: &str, from: &str, file: &str, contents: &str| -> Result<()> {
        scoped_git(&checkout, scope, &["checkout", "-q", "-B", branch, from]);
        fs::write(checkout.join(file), contents)?;
        scoped_git(&checkout, scope, &["add", file]);
        scoped_git(&checkout, scope, &["commit", "-q", "-m", branch]);
        scoped_git(&checkout, scope, &["push", "-q", "origin", branch]);
        Ok(())
    };
    scoped_git(
        &checkout,
        scope,
        &["remote", "add", "origin", "../remote.git"],
    );
    fs::write(checkout.join("README"), "base")?;
    fs::write(checkout.join("shared.txt"), "start\n1\n2\n3\n4\n5\nend\n")?;
    scoped_git(&checkout, scope, &["add", "README", "shared.txt"]);
    scoped_git(&checkout, scope, &["commit", "-q", "-m", "base"]);
    scoped_git(&checkout, scope, &["push", "-q", "origin", "main"]);
    commit("a", "main", "shared.txt", "a\n1\n2\n3\n4\n5\nend\n")?;
    commit("feature", "a", "feature.txt", "feature")?;
    commit("solo", "main", "shared.txt", "solo\n1\n2\n3\n4\n5\nend\n")?;
    commit(
        "compatible",
        "main",
        "shared.txt",
        "start\n1\n2\n3\n4\n5\ncompatible\n",
    )?;
    commit("identical", "main", "shared.txt", "a\n1\n2\n3\n4\n5\nend\n")?;
    commit("clean", "main", "clean.txt", "clean")?;
    Ok(checkout)
}

fn create_among_open_prs(
    fixture: &Fixture,
    checkout: &std::path::Path,
    head: &str,
    open: &str,
) -> Result<Output> {
    create_among_open_prs_command(fixture, checkout, head, open, "main")?
        .args(["--base", "main"])
        .output()
        .map_err(Into::into)
}

fn create_among_open_prs_command(
    fixture: &Fixture,
    checkout: &std::path::Path,
    head: &str,
    open: &str,
    assessment_base: &str,
) -> Result<Command> {
    creation_among_open_prs_command(fixture, checkout, head, open, assessment_base, "create")
}

fn creation_among_open_prs_command(
    fixture: &Fixture,
    checkout: &std::path::Path,
    head: &str,
    open: &str,
    assessment_base: &str,
    operation: &str,
) -> Result<Command> {
    let mut command = fixture.personal_command(operation)?;
    let (packet, _) = fixture.assessment(
        checkout,
        "34dipity/project",
        &format!("origin/{assessment_base}"),
        head,
    )?;
    fs::write(
        &fixture.body,
        Fixture::normalized_body(&fs::read_to_string(&fixture.body)?),
    )?;
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(checkout)
        .env(
            "GIT_CONFIG_GLOBAL",
            fixture.directory.path().join("gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("PWF_FIXTURE_FETCH_CHECKOUT", checkout)
        .env(
            "PWF_FIXTURE_FETCH_BARE",
            fixture.directory.path().join("remote.git"),
        )
        .env("GH_FIXTURE_HEAD", git(checkout, &["rev-parse", head])?)
        .env(
            "GH_FIXTURE_BASE",
            git(
                checkout,
                &["rev-parse", &format!("origin/{assessment_base}")],
            )?,
        )
        .env("GH_FIXTURE_ASSESSMENT", serde_json::to_string(&packet)?)
        .env("GH_FIXTURE_LIST", open)
        .args([
            "--issue",
            "23",
            "--title",
            "fix: preserve edits",
            "--body-file",
        ])
        .arg(&fixture.body)
        .args(["--head", head]);
    Ok(command)
}

fn dependency_fixture() -> Result<(Fixture, PathBuf)> {
    let fixture = Fixture::new(&format!("{BODY}\nCloses #23.\n"))?;
    let checkout = branches(fixture.directory.path())?;
    git(
        &checkout,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/34dipity/project.git",
        ],
    )?;
    Ok((fixture, checkout))
}

#[test]
fn dependency_check_skips_conflicting_bot_release_prs_and_reports_why() -> Result<()> {
    for author in [
        serde_json::json!({"login":"app/p4suta-release-plz"}),
        serde_json::json!({"login":"release-plz[bot]"}),
        serde_json::json!({"login":"release-plz", "type":"Bot"}),
        serde_json::json!({"login":"release-plz", "is_bot":true}),
    ] {
        let (fixture, checkout) = dependency_fixture()?;
        let open = serde_json::json!([{
            "number":5, "title":"Release", "headRefName":"a", "baseRefName":"main",
            "author":author, "mergeable":"MERGEABLE"
        }]);
        let output = create_among_open_prs(&fixture, &checkout, "solo", &open.to_string())?;
        assert!(
            output.status.success(),
            "{author}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("skipped #5 (a): bot author"));
        let log = fixture.log()?;
        assert!(log.contains("\ncreate\n"));
        assert!(log.contains("number,headRefName,baseRefName,isCrossRepository,author,mergeable"));
    }
    Ok(())
}

#[test]
fn dependency_check_skips_conflicting_stale_prs_and_reports_why() -> Result<()> {
    let (fixture, checkout) = dependency_fixture()?;
    let open = r#"[{"number":5,"headRefName":"a","baseRefName":"main","author":{"login":"contributor"},"mergeable":"CONFLICTING"}]"#;
    let output = create_among_open_prs(&fixture, &checkout, "solo", open)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("skipped #5 (a): stale PR already conflicts with its base main")
    );
    assert!(fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn dependency_check_refuses_conflicting_ordinary_prs() -> Result<()> {
    for mergeable in ["MERGEABLE", "UNKNOWN"] {
        let (fixture, checkout) = dependency_fixture()?;
        let open = serde_json::json!([{
            "number":5, "headRefName":"a", "baseRefName":"main",
            "author":{"login":"contributor", "type":"User", "is_bot":false},
            "mergeable":mergeable
        }]);
        let output = create_among_open_prs(&fixture, &checkout, "solo", &open.to_string())?;
        let record = refusal(&output);
        assert_eq!(record["rule"], "pr.dependency");
        assert!(
            record["cause"]
                .as_str()
                .unwrap()
                .contains("conflicts with #5")
        );
        assert!(
            record["next"]
                .as_str()
                .unwrap()
                .ends_with("--head solo --base a")
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains("skipped"));
        assert!(!fixture.log()?.contains("\ncreate\n"));
    }
    Ok(())
}

const STALE_PR: &str = r#"[{"number":5,"headRefName":"stale","baseRefName":"main","author":{"login":"contributor"},"mergeable":"MERGEABLE"}]"#;

/// Opens `stale` on the old main and moves main, so `stale` already conflicts with main in `README`.
/// The branch `fresh` then starts on the moved main with one edit.
fn inherited_conflict(file: &str, contents: &str) -> Result<(Fixture, PathBuf)> {
    let (fixture, checkout) = dependency_fixture()?;
    let scope = fixture.directory.path();
    let commit = |branch: &str, from: &str, file: &str, contents: &str| -> Result<()> {
        scoped_git(&checkout, scope, &["checkout", "-q", "-B", branch, from]);
        fs::write(checkout.join(file), contents)?;
        scoped_git(&checkout, scope, &["commit", "-q", "-am", branch]);
        scoped_git(&checkout, scope, &["push", "-q", "../remote.git", branch]);
        Ok(())
    };
    commit("stale", "main", "README", "stale")?;
    commit(
        "stale",
        "stale",
        "shared.txt",
        "stale\n1\n2\n3\n4\n5\nend\n",
    )?;
    commit("main", "main", "README", "moved")?;
    commit("fresh", "main", file, contents)?;
    let refspec = "+refs/heads/*:refs/remotes/origin/*";
    scoped_git(&checkout, scope, &["fetch", "-q", "../remote.git", refspec]);
    Ok((fixture, checkout))
}

#[test]
fn dependency_check_ignores_a_conflict_that_the_other_head_already_has_with_the_trunk() -> Result<()>
{
    let (fixture, checkout) = inherited_conflict("shared.txt", "start\n1\n2\n3\n4\n5\nfresh\n")?;
    let output = create_among_open_prs(&fixture, &checkout, "fresh", STALE_PR)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ignored #5 (stale): it already conflicts with main in README\n"));
    assert!(fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn dependency_check_refuses_conflicts_beyond_the_one_the_other_head_has_with_the_trunk()
-> Result<()> {
    for (file, contents) in [
        ("shared.txt", "fresh\n1\n2\n3\n4\n5\nend\n"),
        ("README", "fresh"),
    ] {
        let (fixture, checkout) = inherited_conflict(file, contents)?;
        let output = create_among_open_prs(&fixture, &checkout, "fresh", STALE_PR)?;
        let record = refusal(&output);
        assert_eq!(record["rule"], "pr.dependency", "{file}");
        let next = record["next"].as_str().unwrap();
        assert!(next.ends_with("--head fresh --base stale"), "{next}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("ignored"));
        assert!(!fixture.log()?.contains("\ncreate\n"));
    }
    Ok(())
}

#[test]
fn dependency_check_compares_root_paths_from_a_subdirectory() -> Result<()> {
    let (fixture, checkout) = inherited_conflict("README", "fresh")?;
    let subdirectory = checkout.join("nested");
    fs::create_dir(&subdirectory)?;
    let output = create_among_open_prs_command(&fixture, &checkout, "fresh", STALE_PR, "main")?
        .args(["--base", "main"])
        .current_dir(&subdirectory)
        .output()?;
    assert!(!output.status.success());
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.dependency", "{record}");
    assert!(!fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn dependency_check_counts_a_conflict_that_lists_no_file() -> Result<()> {
    let (fixture, checkout) = dependency_fixture()?;
    let scope = fixture.directory.path();
    let git = |arguments: &[&str]| scoped_git(&checkout, scope, arguments);
    let write = |file: &str, contents: &str| fs::write(checkout.join(file), contents);
    git(&["checkout", "-q", "main"]);
    for directory in ["dir", "x", "y"] {
        fs::create_dir(checkout.join(directory))?;
    }
    write("dir/a", "a\n")?;
    write("dir/b", "b\n")?;
    git(&["add", "dir"]);
    git(&["commit", "-q", "-m", "directory"]);
    git(&["checkout", "-q", "-b", "stale"]);
    git(&["mv", "dir/a", "x/a"]);
    git(&["mv", "dir/b", "y/b"]);
    write("README", "stale")?;
    write("shared.txt", "stale\n1\n2\n3\n4\n5\nend\n")?;
    git(&["commit", "-q", "-am", "stale"]);
    git(&["checkout", "-q", "main"]);
    write("README", "moved")?;
    git(&["commit", "-q", "-am", "moved"]);
    git(&["checkout", "-q", "-b", "fresh"]);
    write("dir/new", "new\n")?;
    write("shared.txt", "start\n1\n2\n3\n4\n5\nfresh\n")?;
    git(&["add", "dir/new"]);
    git(&["commit", "-q", "-am", "fresh"]);
    git(&["push", "-q", "../remote.git", "main", "stale", "fresh"]);
    git(&[
        "fetch",
        "-q",
        "../remote.git",
        "+refs/heads/*:refs/remotes/origin/*",
    ]);
    let output = create_among_open_prs(&fixture, &checkout, "fresh", STALE_PR)?;
    assert!(!output.status.success());
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.dependency", "{record}");
    assert!(!fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn a_stack_member_keeps_dependency_checks_for_prs_outside_its_parent_chain() -> Result<()> {
    let (fixture, checkout) = dependency_fixture()?;
    let scope = fixture.directory.path();
    scoped_git(
        &checkout,
        scope,
        &["checkout", "-q", "-B", "external", "main"],
    );
    fs::write(checkout.join("feature.txt"), "external change\n")?;
    scoped_git(&checkout, scope, &["add", "feature.txt"]);
    scoped_git(&checkout, scope, &["commit", "-q", "-m", "external"]);
    scoped_git(
        &checkout,
        scope,
        &["push", "-q", "../remote.git", "external"],
    );
    scoped_git(&checkout, scope, &["checkout", "-q", "feature"]);
    let parent = git(&checkout, &["rev-parse", "a"])?;
    let other = git(&checkout, &["rev-parse", "external"])?;
    let mut foreign = owned_work(5, "external", "main", &other, "34dipity/project");
    foreign["user"]["login"] = serde_json::json!("contributor");
    let pulls = serde_json::json!([
        owned_work(4, "a", "main", &parent, "34dipity/project"),
        foreign
    ]);
    let open = serde_json::json!([
        {"number":4,"headRefName":"a","baseRefName":"main","author":{"login":"34dipity"},"mergeable":"MERGEABLE"},
        {"number":5,"headRefName":"external","baseRefName":"main","author":{"login":"contributor"},"mergeable":"MERGEABLE"}
    ]);
    let output =
        create_among_open_prs_command(&fixture, &checkout, "feature", &open.to_string(), "a")?
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .output()?;
    assert_eq!(refusal(&output)["rule"], "pr.dependency");
    assert!(!fixture.log()?.contains("\ncreate\n"));
    Ok(())
}

#[test]
fn overlapping_prs_require_a_clean_merge_without_changing_the_checkout() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");
    let fixture = Fixture::new(&closed)?;
    let checkout = branches(fixture.directory.path())?;
    git(
        &checkout,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/34dipity/project.git",
        ],
    )?;
    let create = |head: &str, open: &str| create_among_open_prs(&fixture, &checkout, head, open);
    let open = r#"[{"number":5,"headRefName":"a","baseRefName":"main"}]"#;
    let quoted = platform::refusal::command(&[fixture.body.display().to_string()]);
    let record = refusal(&create("feature", open)?);
    assert_eq!(record["rule"], "pr.dependency");
    assert_eq!(
        record["next"],
        format!(
            "pr-workflow stack create --repo 34dipity/project --issue 23 --title 'fix: preserve edits' --body-file {quoted} --head feature --base a"
        )
    );
    let record = refusal(&create("solo", open)?);
    assert_eq!(record["rule"], "pr.dependency");
    assert!(
        record["cause"]
            .as_str()
            .unwrap()
            .contains("conflicts with #5")
    );
    assert!(
        record["next"]
            .as_str()
            .unwrap()
            .ends_with("--head solo --base a")
    );
    assert!(!fixture.log()?.contains("\ncreate\n"));
    fs::write(checkout.join("staged.txt"), "staged")?;
    scoped_git(&checkout, fixture.directory.path(), &["add", "staged.txt"]);
    fs::write(checkout.join("shared.txt"), "unstaged")?;
    fs::write(checkout.join("untracked.txt"), "untracked")?;
    let index = fs::read(checkout.join(".git/index"))?;
    let head_before = scoped_git(&checkout, fixture.directory.path(), &["rev-parse", "HEAD"]);
    for head in ["compatible", "identical", "clean"] {
        let output = create(head, open)?;
        assert!(
            output.status.success(),
            "{head}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 3);
    let two = r#"[{"number":6,"headRefName":"compatible","baseRefName":"main"},{"number":5,"headRefName":"a","baseRefName":"main"}]"#;
    let record = refusal(&create("solo", two)?);
    assert!(
        record["cause"]
            .as_str()
            .unwrap()
            .contains("conflicts with #5")
    );
    scoped_git(
        &checkout,
        fixture.directory.path(),
        &["config", "merge.renames", "invalid"],
    );
    let output = create("compatible", open)?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("merge-tree"));
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 3);
    assert_eq!(fs::read(checkout.join(".git/index"))?, index);
    assert_eq!(
        scoped_git(&checkout, fixture.directory.path(), &["rev-parse", "HEAD"]),
        head_before
    );
    assert_eq!(fs::read_to_string(checkout.join("shared.txt"))?, "unstaged");
    assert_eq!(fs::read_to_string(checkout.join("staged.txt"))?, "staged");
    assert_eq!(
        fs::read_to_string(checkout.join("untracked.txt"))?,
        "untracked"
    );
    Ok(())
}

#[test]
fn an_independent_creation_keeps_its_reason_in_owner_local_state() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let reason = "Urgent correction unrelated to the open stack";
    let output = fixture
        .command("create")?
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature", "--independent", reason])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let local = fixture
        .directory
        .path()
        .join(".local/state/pr-workflow/independent/owner__project");
    let records = fs::read_dir(local)?
        .map(|entry| fs::read_to_string(entry?.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    assert!(records.iter().any(|record| record.contains(reason)));
    let log = fixture.log()?;
    assert!(log.contains("\ncreate\n"));
    assert!(
        !log.contains(reason),
        "the local reason reached GitHub: {log}"
    );
    Ok(())
}

#[test]
fn existing_pr_start_preserves_unrelated_work_units() -> Result<()> {
    for login in ["34dipity", "renovate[bot]"] {
        let fixture = Fixture::new(BODY)?;
        let mut pulls: Vec<_> = (1..=4)
            .map(|number| {
                owned_work(
                    number,
                    &format!("work-{number}"),
                    "main",
                    &fixture.base,
                    "owner/project",
                )
            })
            .collect();
        let mut current = owned_work(10, "feature", "main", &fixture.head, "owner/project");
        current["user"]["login"] = login.into();
        pulls.push(current);
        let index = fs::read(fixture.directory.path().join(".git/index"))?;
        let output = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", serde_json::to_string(&pulls)?)
            .output()?;
        assert!(
            output.status.success(),
            "{login}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(fixture.directory.path().join(".git/index"))?,
            index
        );
        assert_eq!(
            git(fixture.directory.path(), &["rev-parse", "HEAD"])?,
            fixture.head
        );
        let creation = fixture
            .command("create")?
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--head", "feature"])
            .env("GH_FIXTURE_PULLS", serde_json::to_string(&pulls)?)
            .output()?;
        assert_eq!(refusal(&creation)["rule"], "pr.work-units");
        assert!(!fixture.log()?.contains("\ncreate\n"));
        let declaration = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", serde_json::to_string(&pulls)?)
            .args(["--independent", "Declare independent work"])
            .output()?;
        assert_eq!(refusal(&declaration)["rule"], "pr.work-units");
    }
    Ok(())
}

#[test]
fn existing_pr_start_rejects_foreign_and_invalid_subjects() -> Result<()> {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        RepositoryId,
        RepositoryName,
        Unavailable,
        Commit,
        Destination,
        Missing,
        Duplicate,
    }
    for fault in [
        Fault::RepositoryId,
        Fault::RepositoryName,
        Fault::Unavailable,
        Fault::Commit,
        Fault::Destination,
        Fault::Missing,
        Fault::Duplicate,
    ] {
        let fixture = Fixture::new(BODY)?;
        let mut pulls: Vec<_> = (1..=4)
            .map(|number| {
                owned_work(
                    number,
                    &format!("work-{number}"),
                    "main",
                    &fixture.base,
                    "owner/project",
                )
            })
            .collect();
        let mut current = owned_work(10, "feature", "main", &fixture.head, "owner/project");
        current["user"]["login"] = "renovate[bot]".into();
        match fault {
            Fault::RepositoryId => current["head"]["repo"]["id"] = 38.into(),
            Fault::RepositoryName => current["head"]["repo"]["full_name"] = "other/project".into(),
            Fault::Unavailable => current["head"]["repo"] = serde_json::Value::Null,
            Fault::Commit => current["head"]["sha"] = "incomplete".into(),
            Fault::Destination => {
                current["html_url"] = "https://github.com/other/project/pull/10".into();
            }
            Fault::Missing => current["head"]["ref"] = "other".into(),
            Fault::Duplicate => {
                let mut duplicate = current.clone();
                duplicate["number"] = 11.into();
                duplicate["html_url"] = "https://github.com/owner/project/pull/11".into();
                pulls.push(duplicate);
            }
        }
        pulls.push(current);
        let output = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", serde_json::to_string(&pulls)?)
            .output()?;
        assert!(
            !output.status.success(),
            "{fault:?}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(!fixture.log()?.contains("\ncreate\n"));
    }
    Ok(())
}

/// Opens owned PR #4 on a branch that `feature` doesn't include, and returns its head and the open PR listing.
fn divergent_tip(fixture: &Fixture) -> Result<(String, serde_json::Value)> {
    git(
        fixture.directory.path(),
        &[
            "switch",
            "--quiet",
            "--create",
            "divergent-parent",
            &fixture.base,
        ],
    )?;
    fs::write(
        fixture.directory.path().join("parent.txt"),
        "Parent change.\n",
    )?;
    git(fixture.directory.path(), &["add", "parent.txt"])?;
    git(
        fixture.directory.path(),
        &["commit", "--quiet", "-m", "parent"],
    )?;
    let parent = git(fixture.directory.path(), &["rev-parse", "HEAD"])?;
    git(fixture.directory.path(), &["switch", "--quiet", "feature"])?;
    let pulls = serde_json::json!([owned_work(
        4,
        "divergent-parent",
        "main",
        &parent,
        "owner/project"
    )]);
    Ok((parent, pulls))
}

/// The independent work records `start` keeps for the fixture repository, with their paths.
fn independent_records(fixture: &Fixture) -> Result<Vec<(PathBuf, serde_json::Value)>> {
    let directory = fixture
        .context_home
        .path()
        .join(".local/state/pr-workflow/independent/owner__project");
    if !directory.try_exists()? {
        return Ok(Vec::new());
    }
    fs::read_dir(directory)?
        .map(|entry| {
            let path = entry?.path();
            let record = serde_json::from_slice(&fs::read(&path)?)?;
            Ok((path, record))
        })
        .collect()
}

#[test]
fn start_requires_the_open_stack_tip_or_an_independent_declaration() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (parent, pulls) = divergent_tip(&fixture)?;
    let output = fixture
        .command("start")?
        .env("GH_FIXTURE_PULLS", pulls.to_string())
        .output()?;
    let refused = refusal(&output);
    assert_eq!(refused["rule"], "pr.stack-tip");
    assert_eq!(
        refused["cause"],
        "feature must include open stack tip #4 (divergent-parent) before new work starts; merge the tip for related work, or declare unrelated work with --independent <reason>"
    );
    assert_eq!(refused["next"], format!("git merge --no-edit {parent}"));
    assert_eq!(
        refused["evidence"],
        serde_json::json!([format!(
            "open stack tip #4 (divergent-parent) at {parent} is not an ancestor of feature at {}",
            fixture.head
        )])
    );
    let independent = fixture
        .command("start")?
        .env("GH_FIXTURE_PULLS", pulls.to_string())
        .args([
            "--independent",
            "Urgent correction unrelated to the divergent parent",
        ])
        .output()?;
    assert!(
        independent.status.success(),
        "{}",
        String::from_utf8_lossy(&independent.stderr)
    );
    Ok(())
}

#[test]
fn a_start_refresh_keeps_its_independent_declaration_on_the_same_and_descendant_commits()
-> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    let (_, pulls) = divergent_tip(&fixture)?;
    let reason = "Urgent correction unrelated to the divergent parent";
    let declared = fixture
        .command("start")?
        .env("GH_FIXTURE_PULLS", pulls.to_string())
        .args(["--independent", reason])
        .output()?;
    assert!(
        declared.status.success(),
        "{}",
        String::from_utf8_lossy(&declared.stderr)
    );
    let started_at = fixture.head.clone();
    for descendant in [false, true] {
        if descendant {
            fs::write(
                fixture.directory.path().join("work.txt"),
                "Independent change.\n",
            )?;
            git(fixture.directory.path(), &["add", "work.txt"])?;
            git(
                fixture.directory.path(),
                &["commit", "--quiet", "-m", "work"],
            )?;
            fixture.head = git(fixture.directory.path(), &["rev-parse", "HEAD"])?;
        }
        let refreshed = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .output()?;
        assert!(
            refreshed.status.success(),
            "descendant {descendant}: {}",
            String::from_utf8_lossy(&refreshed.stderr)
        );
        let records = independent_records(&fixture)?;
        assert_eq!(records.len(), 1, "descendant {descendant}");
        let (_, record) = &records[0];
        assert_eq!(record["reason"], reason);
        assert_eq!(record["started_at"], started_at.as_str());
        assert!(record["pr"].is_null());
    }
    Ok(())
}

/// The record field a refresh must match, or the head move that leaves the declared history.
#[derive(Clone, Copy, Debug)]
enum OtherWork {
    Login,
    Destination,
    SourceId,
    SourceName,
    Branch,
    Issue,
    History,
}

impl OtherWork {
    const ALL: [Self; 7] = [
        Self::Login,
        Self::Destination,
        Self::SourceId,
        Self::SourceName,
        Self::Branch,
        Self::Issue,
        Self::History,
    ];

    /// Rewrites the fixture's one independent record, or moves `feature` off its starting commit, and returns the record path.
    fn apply(self, fixture: &mut Fixture) -> Result<PathBuf> {
        let records = independent_records(fixture)?;
        anyhow::ensure!(records.len() == 1, "{self:?}: {records:?}");
        let (path, mut record) = records.into_iter().next().context("record")?;
        match self {
            Self::Login => record["login"] = "someone-else".into(),
            Self::Destination => record["repository_id"] = 38.into(),
            Self::SourceId => record["source_id"] = 38.into(),
            Self::SourceName => record["source"] = "other/project".into(),
            Self::Branch => record["branch"] = "other".into(),
            Self::Issue => record["issue"] = 99.into(),
            Self::History => {
                let sibling = fixture.sibling_head("sibling")?;
                git(
                    fixture.directory.path(),
                    &["update-ref", "refs/heads/feature", &sibling],
                )?;
                fixture.head = sibling;
            }
        }
        fs::write(&path, serde_json::to_vec(&record)?)?;
        Ok(path)
    }
}

#[test]
fn a_start_refresh_for_other_work_still_needs_its_own_declaration() -> Result<()> {
    for other in OtherWork::ALL {
        let mut fixture = Fixture::new(BODY)?;
        let (_, pulls) = divergent_tip(&fixture)?;
        let declared = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .args(["--independent", "Urgent correction for other work"])
            .output()?;
        assert!(
            declared.status.success(),
            "{other:?}: {}",
            String::from_utf8_lossy(&declared.stderr)
        );
        let path = other.apply(&mut fixture)?;
        let stored = fs::read(&path)?;
        let refreshed = fixture
            .command("start")?
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .output()?;
        assert_eq!(refusal(&refreshed)["rule"], "pr.stack-tip", "{other:?}");
        assert_eq!(fs::read(&path)?, stored, "{other:?}");
    }
    Ok(())
}

#[test]
fn a_start_refresh_without_open_work_still_drops_a_declaration_for_other_work() -> Result<()> {
    for other in OtherWork::ALL {
        let mut fixture = Fixture::new(BODY)?;
        let declared = fixture
            .command("start")?
            .args(["--independent", "Urgent correction for other work"])
            .output()?;
        assert!(
            declared.status.success(),
            "{other:?}: {}",
            String::from_utf8_lossy(&declared.stderr)
        );
        other.apply(&mut fixture)?;
        let refreshed = fixture.command("start")?.output()?;
        assert!(
            refreshed.status.success(),
            "{other:?}: {}",
            String::from_utf8_lossy(&refreshed.stderr)
        );
        assert!(independent_records(&fixture)?.is_empty(), "{other:?}");
    }
    Ok(())
}

#[test]
fn a_creation_refuses_a_start_declaration_for_other_work() -> Result<()> {
    for other in OtherWork::ALL {
        let mut fixture = Fixture::new(BODY)?;
        let declared = fixture
            .command("start")?
            .args(["--independent", "Urgent correction for other work"])
            .output()?;
        assert!(
            declared.status.success(),
            "{other:?}: {}",
            String::from_utf8_lossy(&declared.stderr)
        );
        other.apply(&mut fixture)?;
        let created = fixture
            .command("create")?
            .env("HOME", fixture.context_home.path())
            .env("USERPROFILE", fixture.context_home.path())
            .args(["--title", "fix: preserve edits", "--body-file"])
            .arg(&fixture.body)
            .args(["--head", "feature"])
            .output()?;
        let expected = match other {
            OtherWork::History => "feature no longer descends from its independent start",
            _ => "independent start belongs to another source or issue",
        };
        let stderr = String::from_utf8_lossy(&created.stderr);
        assert!(
            !created.status.success() && stderr.contains(expected),
            "{other:?}: {stderr}"
        );
        assert!(!fixture.log()?.contains("\ncreate\n"), "{other:?}");
    }
    Ok(())
}

#[test]
fn an_independent_start_carries_its_reason_through_descendant_commits_into_creation() -> Result<()>
{
    let mut fixture = Fixture::new(BODY)?;
    let reason = "Urgent correction outside the current stack";
    let started = fixture
        .command("start")?
        .args(["--independent", reason])
        .output()?;
    assert!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    fs::write(
        fixture.directory.path().join("work.txt"),
        "Independent change.\n",
    )?;
    git(fixture.directory.path(), &["add", "work.txt"])?;
    git(
        fixture.directory.path(),
        &["commit", "--quiet", "-m", "work"],
    )?;
    fixture.head = git(fixture.directory.path(), &["rev-parse", "HEAD"])?;
    let created = fixture
        .command("create")?
        .env("HOME", fixture.context_home.path())
        .env("USERPROFILE", fixture.context_home.path())
        .args(["--title", "fix: preserve edits", "--body-file"])
        .arg(&fixture.body)
        .args(["--head", "feature"])
        .output()?;
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(!fixture.log()?.contains(reason));
    let directory = fixture
        .context_home
        .path()
        .join(".local/state/pr-workflow/independent/owner__project");
    let records = fs::read_dir(directory)?
        .map(|entry| {
            Ok(serde_json::from_slice::<serde_json::Value>(&fs::read(
                entry?.path(),
            )?)?)
        })
        .collect::<Result<Vec<_>>>()?;
    assert!(
        records
            .iter()
            .any(|record| record["reason"] == reason && record["pr"] == 17)
    );
    Ok(())
}

#[test]
fn a_branch_move_after_ancestry_validation_cannot_authorize_another_head() -> Result<()> {
    let mut fixture = Fixture::new(BODY)?;
    git(
        fixture.directory.path(),
        &["switch", "--quiet", "--create", "parent", &fixture.base],
    )?;
    fs::write(
        fixture.directory.path().join("parent.txt"),
        "Parent change.\n",
    )?;
    git(fixture.directory.path(), &["add", "parent.txt"])?;
    git(
        fixture.directory.path(),
        &["commit", "--quiet", "-m", "parent"],
    )?;
    let parent = git(fixture.directory.path(), &["rev-parse", "HEAD"])?;
    git(fixture.directory.path(), &["switch", "--quiet", "feature"])?;
    git(
        fixture.directory.path(),
        &["merge", "--quiet", "--no-edit", &parent],
    )?;
    fixture.head = git(fixture.directory.path(), &["rev-parse", "HEAD"])?;
    let tree = git(fixture.directory.path(), &["rev-parse", "HEAD^{tree}"])?;
    let alternate = git(
        fixture.directory.path(),
        &["commit-tree", &tree, "-p", &fixture.base, "-m", "alternate"],
    )?;
    let output = fixture
        .command("start")?
        .env(
            "GH_FIXTURE_PULLS",
            serde_json::json!([owned_work(4, "parent", "main", &parent, "owner/project")])
                .to_string(),
        )
        .env("GH_FIXTURE_AFTER_ANCESTRY_HEAD", &alternate)
        .output()?;
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("work branch changed"));
    assert_eq!(
        git(fixture.directory.path(), &["rev-parse", "HEAD"])?,
        alternate
    );
    assert_eq!(
        git(fixture.directory.path(), &["status", "--porcelain"])?,
        ""
    );
    Ok(())
}

#[test]
fn an_independent_creation_requires_a_reason() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let output = fixture.command("create")?.arg("--independent").output()?;
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("a value is required for '--independent <REASON>'")
    );
    assert!(!fixture.log.exists());
    Ok(())
}

/// The binary in Git's own exec path, so a run never meets whichever guard the host installed.
fn native_git(checkout: &std::path::Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(checkout, &["--exec-path"])?)
        .join(format!("git{}", std::env::consts::EXE_SUFFIX)))
}

impl Fixture {
    fn stack_log(&self) -> String {
        fs::read_to_string(self.directory.path().join("gh-stack.log")).unwrap_or_default()
    }

    /// A checkout of `34dipity/project` on `topic`, whose lease file the gh-stack fixture compares with the token it receives.
    fn stack_checkout(&self, origin: &str) -> Result<(PathBuf, PathBuf)> {
        let scope = self.directory.path();
        fs::write(scope.join("gitconfig"), "")?;
        scoped_git(scope, scope, &["init", "-q", "-b", "topic", "checkout"]);
        let checkout = scope.join("checkout");
        scoped_git(&checkout, scope, &["remote", "add", "origin", origin]);
        git(&checkout, &["config", "user.name", "Fixture"])?;
        git(&checkout, &["config", "user.email", "fixture@example.com"])?;
        fs::write(checkout.join("README"), "Stack base.\n")?;
        scoped_git(&checkout, scope, &["add", "README"]);
        scoped_git(&checkout, scope, &["commit", "-q", "-m", "stack base"]);
        let base = git(&checkout, &["rev-parse", "HEAD"])?;
        scoped_git(
            &checkout,
            scope,
            &["update-ref", "refs/remotes/origin/main", &base],
        );
        fs::write(checkout.join("parent.txt"), "Parent change.\n")?;
        scoped_git(&checkout, scope, &["add", "parent.txt"]);
        scoped_git(&checkout, scope, &["commit", "-q", "-m", "stack parent"]);
        let parent = git(&checkout, &["rev-parse", "HEAD"])?;
        scoped_git(
            &checkout,
            scope,
            &["update-ref", "refs/heads/parent", &parent],
        );
        scoped_git(
            &checkout,
            scope,
            &["update-ref", "refs/remotes/origin/parent", &parent],
        );
        fs::write(checkout.join("topic.txt"), "Prior topic change.\n")?;
        scoped_git(&checkout, scope, &["add", "topic.txt"]);
        scoped_git(
            &checkout,
            scope,
            &["commit", "-q", "-m", "prior stack topic"],
        );
        let prior = git(&checkout, &["rev-parse", "HEAD"])?;
        scoped_git(
            &checkout,
            scope,
            &["update-ref", "refs/heads/prior-topic", &prior],
        );
        fs::write(checkout.join("topic.txt"), "Topic change.\n")?;
        scoped_git(&checkout, scope, &["add", "topic.txt"]);
        scoped_git(&checkout, scope, &["commit", "-q", "-m", "stack topic"]);
        let repository = scope.join("origin.git");
        let remote = repository.to_str().context("fixture remote path")?;
        scoped_git(scope, scope, &["init", "-q", "--bare", remote]);
        scoped_git(&repository, scope, &["config", "user.name", "Fixture"]);
        scoped_git(
            &repository,
            scope,
            &["config", "user.email", "fixture@example.com"],
        );
        for arguments in [
            &["remote", "set-url", "--push", "origin", remote][..],
            &[
                "push",
                "-q",
                "origin",
                "origin/main:refs/heads/main",
                "parent",
                "prior-topic",
                "topic",
            ],
        ] {
            scoped_git(&checkout, scope, arguments);
        }
        Ok((checkout.clone(), checkout.join(".git/dotguard-stack.lease")))
    }

    fn stack_command(
        &self,
        checkout: &std::path::Path,
        lease: &std::path::Path,
        arguments: &[&str],
    ) -> Result<Command> {
        let mut command = self.personal_command(&format!("stack {}", arguments[0]))?;
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(checkout)
            .env("GIT_CONFIG_GLOBAL", self.directory.path().join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PWF_FIXTURE_REAL_GIT", native_git(checkout)?)
            .env("GH_STACK_FIXTURE_LEASE", lease)
            .args(&arguments[1..]);
        if arguments[0] == "create" || arguments[0] == "merge" {
            self.assessment(checkout, "34dipity/project", "origin/parent", "HEAD")?;
            fs::write(
                &self.body,
                Fixture::normalized_body(&fs::read_to_string(&self.body)?),
            )?;
            command
                .env("GH_FIXTURE_HEAD", git(checkout, &["rev-parse", "HEAD"])?)
                .env(
                    "GH_FIXTURE_BASE",
                    git(checkout, &["rev-parse", "origin/parent"])?,
                );
            command.env(
                "GH_FIXTURE_ASSESSMENTS",
                self.assessment_records(
                    checkout,
                    "34dipity/project",
                    &[
                        ("parent", "origin/main"),
                        ("prior-topic", "origin/parent"),
                        ("HEAD", "origin/parent"),
                    ],
                )?,
            );
            command.env(
                "GH_FIXTURE_BASES",
                format!(
                    "{}={}\n{}={}\n{}={}",
                    git(checkout, &["rev-parse", "parent"])?,
                    git(checkout, &["rev-parse", "origin/main"])?,
                    git(checkout, &["rev-parse", "prior-topic"])?,
                    git(checkout, &["rev-parse", "origin/parent"])?,
                    git(checkout, &["rev-parse", "HEAD"])?,
                    git(checkout, &["rev-parse", "origin/parent"])?
                ),
            );
        }
        Ok(command)
    }
}

#[test]
fn a_stacked_pr_is_created_on_its_parent_and_linked_down_to_the_trunk() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");
    let fixture = Fixture::new(&closed)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let list = r#"[{"number":4,"headRefName":"bottom","baseRefName":"main"},{"number":5,"headRefName":"parent","baseRefName":"bottom"}]"#;
    let mut pulls = serde_json::json!([
        owned_work(
            4,
            "bottom",
            "main",
            &git(&checkout, &["rev-parse", "origin/main"])?,
            "34dipity/project"
        ),
        owned_work(
            5,
            "parent",
            "bottom",
            &git(&checkout, &["rev-parse", "parent"])?,
            "34dipity/project"
        )
    ]);
    for pull in pulls.as_array_mut().unwrap() {
        pull["user"]["login"] = serde_json::json!("contributor");
    }
    let create = |base: &str| -> Result<Output> {
        Ok(fixture
            .stack_command(&checkout, &lease, &["create"])?
            .env("GH_FIXTURE_LIST", list)
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .args([
                "--issue",
                "23",
                "--title",
                "fix: preserve edits",
                "--body-file",
            ])
            .arg(&fixture.body)
            .args(["--head", "topic", "--base", base])
            .output()?)
    };
    let output = create("parent")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        fixture.log()?.contains(
            "\ncreate\n--repo\n34dipity/project\n--head\ntopic\n--base\nparent\n--draft\n"
        )
    );
    assert_eq!(
        fixture.stack_log(),
        "gh-stack link --base main 4 5 17 repo=34dipity/project leased=false notifier=1\n"
    );
    let record = refusal(&create("orphan")?);
    assert_eq!(record["rule"], "pr.stack");
    assert_eq!(fixture.log()?.matches("\ncreate\n").count(), 1);
    Ok(())
}

/// A squash-merged branch and one the default branch already holds go, and an unmerged or checked-out branch stays.
#[test]
fn prune_merged_deletes_only_branches_that_merged() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("git@github.com:34dipity/project.git")?;
    let scope = fixture.directory.path();
    let base = git(&checkout, &["rev-parse", "origin/main"])?;
    scoped_git(
        &checkout,
        scope,
        &["update-ref", "refs/heads/landed", &base],
    );
    let prior = git(&checkout, &["rev-parse", "prior-topic"])?;
    let parent = git(&checkout, &["rev-parse", "parent"])?;
    let real = native_git(&checkout)?;
    let pulls = serde_json::json!([
        {"merged_at":"2026-10-20T00:00:00Z","head":{"ref":"prior-topic","sha":prior}},
        {"merged_at":null,"head":{"ref":"parent","sha":parent}}
    ]);
    let prune = |extra: &[&str]| -> Result<Output> {
        let mut command = fixture.personal_command("prune-merged")?;
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        Ok(command
            .current_dir(&checkout)
            .env("PWF_FIXTURE_REAL_GIT", &real)
            .env("GIT_CONFIG_GLOBAL", scope.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GH_FIXTURE_PULLS", pulls.to_string())
            .args(extra)
            .output()?)
    };
    let preview = prune(&["--dry-run"])?;
    let printed = String::from_utf8_lossy(&preview.stdout);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(
        printed.contains("Would delete prior-topic") && printed.contains("Would delete landed")
    );
    assert!(!printed.contains("parent") && !printed.contains("Would delete topic"));
    assert!(git(&checkout, &["branch", "--list", "prior-topic"])?.contains("prior-topic"));

    let output = prune(&[])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let left = git(
        &checkout,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )?;
    let left: Vec<&str> = left.lines().collect();
    assert_eq!(left, ["parent", "topic"]);
    assert!(!lease.exists());
    Ok(())
}

/// The open stack of `stack_checkout`, bottom first.
const RESTACKED_PULLS: &str = r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":11,"headRefName":"prior-topic","baseRefName":"parent"},{"number":17,"headRefName":"topic","baseRefName":"prior-topic"}]"#;

/// Replays `commit` onto `parent` and returns the rebased commit, leaving `topic` checked out.
fn replay(
    checkout: &std::path::Path,
    scope: &std::path::Path,
    commit: &str,
    parent: &str,
) -> String {
    scoped_git(checkout, scope, &["switch", "--quiet", "--detach", parent]);
    scoped_git(checkout, scope, &["cherry-pick", commit]);
    let replayed = scoped_git(checkout, scope, &["rev-parse", "HEAD"]);
    scoped_git(checkout, scope, &["switch", "--quiet", "topic"]);
    replayed
}

/// Starts issue 23 for `body.md` on `topic` inside the stack checkout and returns the environment of that start.
fn start_in_stack(
    fixture: &Fixture,
    checkout: &std::path::Path,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    let key = fixture.signing_key()?;
    for (name, value) in [
        ("gpg.format", "ssh"),
        (
            "user.signingkey",
            key.to_str().context("fixture signing key path")?,
        ),
        (
            "url.https://github.com/34dipity/project.git.insteadOf",
            "https://github.com/34dipity/project.git",
        ),
    ] {
        scoped_git(
            checkout,
            fixture.directory.path(),
            &["config", "--local", name, value],
        );
    }
    let mut start = fixture.personal_command("start")?;
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            start.env_remove(name);
        }
    }
    start
        .current_dir(checkout)
        .env(
            "GIT_CONFIG_GLOBAL",
            fixture.directory.path().join("gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["--issue", "23"]);
    let variables = start
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
        .collect();
    let started = start.output()?;
    anyhow::ensure!(
        started.status.success(),
        "{}",
        String::from_utf8_lossy(&started.stderr)
    );
    Ok(variables)
}

#[test]
fn a_leased_restack_carries_the_issue_context_of_an_unchanged_branch() -> Result<()> {
    for (action, keeps_change, refused) in [
        ("sync", true, false),
        ("sync", false, false),
        ("sync", true, true),
        ("rebase", true, true),
    ] {
        let fixture = Fixture::new(BODY)?;
        let scope = fixture.directory.path();
        let (checkout, lease) =
            fixture.stack_checkout("https://github.com/34dipity/project.git")?;
        let variables = start_in_stack(&fixture, &checkout)?;
        let topic = git(&checkout, &["rev-parse", "topic"])?;
        let prior = git(&checkout, &["rev-parse", "prior-topic"])?;
        let parent = git(&checkout, &["rev-parse", "parent"])?;
        scoped_git(
            &checkout,
            scope,
            &["switch", "--quiet", "--detach", &parent],
        );
        fs::write(checkout.join("upstream.txt"), "Updated parent.\n")?;
        scoped_git(&checkout, scope, &["add", "upstream.txt"]);
        scoped_git(
            &checkout,
            scope,
            &["commit", "--quiet", "-m", "updated parent"],
        );
        let new_parent = scoped_git(&checkout, scope, &["rev-parse", "HEAD"]);
        scoped_git(&checkout, scope, &["switch", "--quiet", "topic"]);
        let new_prior = replay(&checkout, scope, &prior, &new_parent);
        let new_topic = if keeps_change {
            replay(&checkout, scope, &topic, &new_prior)
        } else {
            scoped_git(
                &checkout,
                scope,
                &["switch", "--quiet", "--detach", &new_prior],
            );
            fs::write(checkout.join("topic.txt"), "A different topic change.\n")?;
            scoped_git(
                &checkout,
                scope,
                &["commit", "--quiet", "-am", "different topic"],
            );
            let changed = scoped_git(&checkout, scope, &["rev-parse", "HEAD"]);
            scoped_git(&checkout, scope, &["switch", "--quiet", "topic"]);
            changed
        };
        if refused {
            refuse_pushes(&checkout)?;
        }
        let output = fixture
            .stack_command(&checkout, &lease, &[action])?
            .env("HOME", fixture.context_home.path())
            .env("USERPROFILE", fixture.context_home.path())
            .env("GH_FIXTURE_LIST", RESTACKED_PULLS)
            .env(
                "GH_STACK_FIXTURE_REWRITE",
                format!("parent={new_parent}\nprior-topic={new_prior}\ntopic={new_topic}"),
            )
            .output()?;
        assert_eq!(
            output.status.success(),
            !refused,
            "{action}, keeps change {keeps_change}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(git(&checkout, &["rev-parse", "HEAD"])?, new_topic);
        let root = platform::issue_context::checkout(&checkout)?;
        let paths = [PathBuf::from("body.md")];
        let guarded =
            platform::issue_context::guard_for(&root, &paths, fixture.context_home.path());
        if !keeps_change {
            let error = guarded.expect_err("a changed restack must leave the context behind");
            assert!(
                format!("{error:#}").contains(&format!("issue-context start commit {topic}")),
                "{error:#}"
            );
            continue;
        }
        guarded?;
        fs::write(checkout.join("body.md"), "Work after the restack.\n")?;
        scoped_git(&checkout, scope, &["add", "body.md"]);
        let checked = fixture_process::command(env!("CARGO_BIN_EXE_pr-workflow"), &checkout)
            .current_dir(&checkout)
            .envs(variables.iter().cloned())
            .args(["change-check", "--staged"])
            .output()?;
        assert!(
            checked.status.success(),
            "{}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
    Ok(())
}

#[test]
fn stack_sync_and_rebase_run_gh_stack_under_the_lease_and_release_it() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("git@github.com:34dipity/project.git")?;
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fixture.stack_log(),
        "gh-stack checkout topic repo=34dipity/project leased=true notifier=1\n\
         gh-stack sync repo=34dipity/project leased=true notifier=1\n\
         gh-stack view --json repo=34dipity/project leased=false notifier=1\n"
    );
    assert!(!lease.exists());

    let output = fixture
        .stack_command(&checkout, &lease, &["rebase"])?
        .env("GH_STACK_FIXTURE_EXIT", "3")
        .output()?;
    let record = refusal(&output);
    assert_eq!(record["rule"], "pr.conflict");
    assert_eq!(
        record["next"],
        "pr-workflow stack rebase --repo 34dipity/project --continue"
    );
    assert!(
        fixture
            .stack_log()
            .ends_with("gh-stack rebase repo=34dipity/project leased=true notifier=1\n")
    );
    assert!(!lease.exists());

    fs::write(&lease, "held")?;
    let record = refusal(
        &fixture
            .stack_command(&checkout, &lease, &["sync"])?
            .output()?,
    );
    assert_eq!(record["rule"], "pr.stack");
    assert_eq!(fs::read_to_string(&lease)?, "held");

    let other = Fixture::new(BODY)?;
    let (checkout, lease) = other.stack_checkout("https://github.com/other/project.git")?;
    let record = refusal(
        &other
            .stack_command(&checkout, &lease, &["sync"])?
            .output()?,
    );
    assert_eq!(record["rule"], "pr.stack");
    assert_eq!(other.stack_log(), "");
    Ok(())
}

/// The commit that the stack's remote holds for `branch`.
fn remote_head(scope: &std::path::Path, branch: &str) -> String {
    let reference = format!("refs/heads/{branch}");
    scoped_git(&scope.join("origin.git"), scope, &["rev-parse", &reference])
}

#[test]
fn a_stack_sync_publishes_a_later_commit() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let scope = fixture.directory.path();
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    fs::write(checkout.join("topic.txt"), "Later topic change.\n")?;
    scoped_git(
        &checkout,
        scope,
        &["commit", "-q", "-a", "-m", "later topic"],
    );
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        remote_head(scope, "topic"),
        scoped_git(&checkout, scope, &["rev-parse", "HEAD"])
    );
    Ok(())
}

/// Rebases a copy of each stack branch onto an updated trunk, and returns the branches with their rebased heads, bottom first.
fn rebased_heads(
    checkout: &std::path::Path,
    scope: &std::path::Path,
) -> Result<Vec<(&'static str, String)>> {
    let trunk = &["switch", "--quiet", "--detach", "origin/main"];
    scoped_git(checkout, scope, trunk);
    fs::write(checkout.join("trunk.txt"), "Updated trunk.\n")?;
    scoped_git(checkout, scope, &["add", "trunk.txt"]);
    scoped_git(checkout, scope, &["commit", "-q", "-m", "updated trunk"]);
    let mut base = scoped_git(checkout, scope, &["rev-parse", "HEAD"]);
    let mut heads = Vec::new();
    for branch in ["parent", "prior-topic", "topic"] {
        base = replay(checkout, scope, branch, &base);
        heads.push((branch, base.clone()));
    }
    Ok(heads)
}

/// The rebased heads as the stand-in for gh-stack reads them.
fn rewrites(heads: &[(&str, String)]) -> String {
    let lines: Vec<_> = heads
        .iter()
        .map(|(name, to)| format!("{name}={to}"))
        .collect();
    lines.join("\n")
}

/// Refuses every push from `checkout` until the caller removes the returned pre-push hook.
fn refuse_pushes(checkout: &std::path::Path) -> Result<PathBuf> {
    let hook = checkout.join(".git/hooks/pre-push");
    fs::create_dir_all(checkout.join(".git/hooks"))?;
    fs::write(&hook, "#!/bin/sh\necho 'the hook refuses' >&2\nexit 1\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700))?;
    }
    Ok(hook)
}

/// A stack after a command that rebased every branch.
struct Restacked {
    fixture: Fixture,
    checkout: PathBuf,
    lease: PathBuf,
    heads: Vec<(&'static str, String)>,
    output: Output,
}

impl Restacked {
    fn push(&self) -> Result<Output> {
        Ok(self
            .fixture
            .stack_command(&self.checkout, &self.lease, &["push"])?
            .output()?)
    }
}

fn unpublished_restack() -> Result<Restacked> {
    restacked(&["sync"], true)
}

/// Runs the stack command over rebased branches, while a pre-push hook refuses every push if `refused` holds.
fn restacked(arguments: &[&str], refused: bool) -> Result<Restacked> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let heads = rebased_heads(&checkout, fixture.directory.path())?;
    let hook = refused.then(|| refuse_pushes(&checkout)).transpose()?;
    let output = fixture
        .stack_command(&checkout, &lease, arguments)?
        .env("GH_STACK_FIXTURE_REWRITE", rewrites(&heads))
        .output()?;
    hook.map(fs::remove_file).transpose()?;
    Ok(Restacked {
        fixture,
        checkout,
        lease,
        heads,
        output,
    })
}

/// A second `stack sync` finds nothing to rebase, so its push carries no lease and the remote rejects it.
#[test]
fn stack_push_publishes_a_finished_restack_under_the_lease() -> Result<()> {
    let stack = unpublished_restack()?;
    let output = stack.push()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    for (branch, head) in &stack.heads {
        assert_eq!(
            remote_head(stack.fixture.directory.path(), branch),
            *head,
            "{branch}"
        );
    }
    let log = stack.fixture.stack_log();
    assert!(
        log.contains(
            "gh-stack push --remote origin repo=34dipity/project leased=true notifier=1\n"
        )
    );
    assert_eq!(log.matches("gh-stack sync ").count(), 1, "{log}");
    assert!(!stack.lease.exists());
    Ok(())
}

/// gh-stack's `rebase` pushes nothing, and its next `sync` finds nothing to rebase and pushes without a lease.
#[test]
fn a_stack_rebase_publishes_its_restack() -> Result<()> {
    for arguments in [&["rebase"][..], &["rebase", "--continue"]] {
        let stack = restacked(arguments, false)?;
        for (branch, head) in &stack.heads {
            assert_eq!(remote_head(stack.fixture.directory.path(), branch), *head);
        }
        assert!(stack.output.status.success());
    }
    Ok(())
}

#[test]
fn an_aborted_rebase_publishes_nothing() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let output = fixture
        .stack_command(&checkout, &lease, &["rebase", "--abort"])?
        .output()?;
    assert!(output.status.success());
    assert_eq!(
        fixture.stack_log(),
        "gh-stack rebase --abort repo=34dipity/project leased=true notifier=1\n"
    );
    Ok(())
}

#[test]
fn a_second_refused_push_names_the_unpublished_branches_again() -> Result<()> {
    let stack = unpublished_restack()?;
    refuse_pushes(&stack.checkout)?;
    let output = stack.push()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dotfiles-refusal/2 "));
    assert_eq!(refusal(&output), refusal(&stack.output));
    Ok(())
}

/// Adds an empty commit to the local `branch` and returns to `topic`.
fn commit_on(stack: &Restacked, branch: &str) {
    for arguments in [
        &["switch", "--quiet", branch][..],
        &["commit", "--quiet", "--allow-empty", "-m", "later"],
        &["switch", "--quiet", "topic"],
    ] {
        scoped_git(&stack.checkout, stack.fixture.directory.path(), arguments);
    }
}

#[test]
fn stack_push_publishes_only_the_parent_that_passed_the_restack_check() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let output = stack
        .fixture
        .stack_command(&stack.checkout, &stack.lease, &["push"])?
        .env("GH_STACK_FIXTURE_MOVE_PARENT", "1")
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (branch, head) in &stack.heads {
        assert_eq!(remote_head(scope, branch), *head);
    }
    assert!(String::from_utf8_lossy(&output.stderr).contains("Concurrent update refused"));
    commit_on(&stack, "parent");
    Ok(())
}

#[test]
fn stack_push_refuses_a_member_that_lacks_commits_of_its_parent() -> Result<()> {
    let stack = unpublished_restack()?;
    let published = remote_head(stack.fixture.directory.path(), "topic");
    commit_on(&stack, "parent");
    let output = stack.push()?;
    let record = refusal(&output);
    assert_eq!(
        record["next"],
        "pr-workflow stack sync --repo 34dipity/project"
    );
    assert_eq!(record["evidence"], serde_json::json!(["prior-topic"]));
    let kept = remote_head(stack.fixture.directory.path(), "topic");
    assert_eq!(kept, published);
    Ok(())
}

#[test]
fn stack_push_publishes_a_restack_whose_trunk_moved_later() -> Result<()> {
    let stack = unpublished_restack()?;
    commit_on(&stack, "main");
    let output = stack.push()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    Ok(())
}

/// gh-stack v0.3.0 ends `sync` successfully after a refused push.
#[test]
fn a_refused_push_fails_the_sync_and_names_each_unpublished_branch() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let stderr = String::from_utf8_lossy(&stack.output.stderr);
    assert!(stderr.contains("Push failed: the hook refuses"), "{stderr}");
    assert!(!stack.output.status.success());
    let record = refusal(&stack.output);
    assert_eq!(record["rule"], "pr.stack-publication");
    let mut expected = "pr-workflow stack push --repo 34dipity/project".to_owned();
    for (branch, head) in &stack.heads {
        write!(expected, " --expect-head {branch}:{head}")?;
    }
    assert_eq!(record["next"], expected);
    let unpublished = stack.heads.iter().map(|(branch, head)| {
        let remote = remote_head(scope, branch);
        format!("{branch}: {head} here, {remote} on the remote")
    });
    assert_eq!(
        record["evidence"],
        serde_json::json!(unpublished.collect::<Vec<_>>())
    );
    for (branch, head) in &stack.heads {
        let local = scoped_git(&stack.checkout, scope, &["rev-parse", branch]);
        assert_eq!(local, *head);
        assert_ne!(remote_head(scope, branch), *head);
    }
    let topic = remote_head(scope, "topic");
    commit_on(&stack, "topic");
    let retry = stack
        .fixture
        .stack_command(&stack.checkout, &stack.lease, &["push"])?
        .args(expected.split_whitespace().skip(5))
        .output()?;
    assert!(!retry.status.success());
    assert!(String::from_utf8_lossy(&retry.stderr).contains("stack heads changed"));
    assert_eq!(remote_head(scope, "topic"), topic);
    assert!(!stack.fixture.stack_log().contains("gh-stack push "));
    Ok(())
}

/// Adds a commit to the remote's `branch` that no local branch ever held, and returns it.
fn foreign_commit(scope: &std::path::Path, branch: &str) -> String {
    let remote = scope.join("origin.git");
    let base = remote_head(scope, branch);
    let tree = format!("{base}^{{tree}}");
    let commit = ["commit-tree", &tree, "-p", &base, "-m", "foreign"];
    let commit = scoped_git(&remote, scope, &commit);
    let reference = format!("refs/heads/{branch}");
    scoped_git(&remote, scope, &["update-ref", &reference, &commit]);
    commit
}

fn mirror_of(scope: &std::path::Path, checkout: &std::path::Path) -> Result<PathBuf> {
    scoped_git(
        scope,
        scope,
        &["clone", "--bare", "-q", "origin.git", "mirror.git"],
    );
    let original = scope.join("origin.git");
    let mirror = scope.join("mirror.git");
    let set_url = |path: &std::path::Path, add: bool| -> Result<()> {
        let mut args = vec!["remote", "set-url", "--push"];
        if add {
            args.push("--add");
        }
        args.extend(["origin", path.to_str().context("fixture remote path")?]);
        scoped_git(checkout, scope, &args);
        Ok(())
    };
    set_url(&mirror, false)?;
    set_url(&original, true)?;
    Ok(mirror)
}

#[test]
fn stack_rebase_never_publishes_another_checkout() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let scope = fixture.directory.path();
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    scoped_git(&checkout, scope, &["branch", "other"]);
    let heads = rebased_heads(&checkout, scope)?;
    let output = fixture
        .stack_command(&checkout, &lease, &["rebase"])?
        .env("GH_STACK_FIXTURE_REWRITE", rewrites(&heads))
        .env("GH_STACK_FIXTURE_SWITCH_AFTER_REBASE", "other")
        .output()?;
    assert!(!fixture.stack_log().contains("gh-stack push "));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("checkout changed"));
    assert!(!lease.exists());
    Ok(())
}

#[test]
fn stack_sync_never_accepts_the_publication_of_a_different_stack() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let scope = fixture.directory.path();
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    scoped_git(&checkout, scope, &["branch", "other"]);
    scoped_git(&checkout, scope, &["push", "-q", "origin", "other"]);
    let original = remote_head(scope, "topic");
    let heads = rebased_heads(&checkout, scope)?;
    refuse_pushes(&checkout)?;
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .env("GH_STACK_FIXTURE_REWRITE", rewrites(&heads))
        .env("GH_STACK_FIXTURE_SWITCH_AFTER_SYNC", "other")
        .output()?;
    assert_eq!(remote_head(scope, "topic"), original);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("checkout changed"), "{message}");
    assert!(!message.contains("stack push"));
    assert!(!lease.exists());
    Ok(())
}

#[test]
fn stack_sync_accepts_different_descendants_at_each_push_destination() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let scope = fixture.directory.path();
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let mirror = mirror_of(scope, &checkout)?;
    let topic = remote_head(scope, "topic");
    let foreign = foreign_commit(scope, "topic");
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .output()?;
    assert!(output.status.success());
    assert_eq!(scoped_git(&mirror, scope, &["rev-parse", "topic"]), topic);
    assert_eq!(remote_head(scope, "topic"), foreign);
    Ok(())
}

#[test]
fn stack_push_reports_the_hook_failure_without_exposing_the_destination() -> Result<()> {
    let stack = unpublished_restack()?;
    mirror_of(stack.fixture.directory.path(), &stack.checkout)?;
    let hook = refuse_pushes(&stack.checkout)?;
    fs::write(
        hook,
        "#!/bin/sh\necho 'dependency check refused' >&2\necho \"target $2\" >&2\necho 'https://user:sample@mirror.invalid/repo' >&2\nexit 1\n",
    )?;
    let output = stack.push()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dependency check refused"));
    assert!(!stderr.contains("mirror.git"));
    assert!(!stderr.contains("user:sample"));
    assert_eq!(refusal(&output), refusal(&stack.output));
    Ok(())
}

#[test]
fn stack_push_takes_its_lease_from_the_only_push_destination() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let mirror = mirror_of(scope, &stack.checkout)?;
    let url = mirror.to_str().context("mirror path")?;
    scoped_git(
        &stack.checkout,
        scope,
        &["config", "--replace-all", "remote.origin.pushurl", url],
    );
    let prior = remote_head(scope, "prior-topic");
    scoped_git(
        &scope.join("origin.git"),
        scope,
        &["update-ref", "refs/heads/topic", &prior],
    );
    let hook = refuse_pushes(&stack.checkout)?;
    fs::write(&hook, "#!/bin/sh\necho \"blocked at $2\" >&2\nexit 1\n")?;
    let blocked = stack.push()?;
    assert!(!blocked.status.success());
    fs::remove_file(hook)?;
    let retry = stack.push()?;
    assert_eq!(
        retry.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&retry.stderr)
    );
    let message = String::from_utf8_lossy(&blocked.stderr);
    assert!(message.contains("blocked at"));
    assert!(!message.contains(url));
    for (branch, head) in &stack.heads {
        assert_eq!(scoped_git(&mirror, scope, &["rev-parse", branch]), *head);
    }
    assert_eq!(remote_head(scope, "topic"), prior);
    let remote = ["remote", "get-url", "--push", "origin"];
    assert_eq!(scoped_git(&stack.checkout, scope, &remote), url);
    Ok(())
}

#[test]
fn stack_push_retries_the_destinations_that_lack_the_restack() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let mirror = mirror_of(scope, &stack.checkout)?;
    let source = stack.checkout.to_str().context("checkout path")?;
    for (branch, _) in &stack.heads {
        let spec = format!("+refs/heads/{branch}:refs/heads/{branch}");
        scoped_git(&mirror, scope, &["fetch", "--quiet", source, &spec]);
    }
    let destinations = ["remote", "get-url", "--push", "--all", "origin"];
    let before = scoped_git(&stack.checkout, scope, &destinations);
    let output = stack.push()?;
    assert!(output.status.success());
    assert_eq!(scoped_git(&stack.checkout, scope, &destinations), before);
    for (branch, head) in &stack.heads {
        assert_eq!(remote_head(scope, branch), *head);
        assert_eq!(scoped_git(&mirror, scope, &["rev-parse", branch]), *head);
    }
    assert_eq!(
        stack.fixture.stack_log().matches("gh-stack push ").count(),
        1
    );
    Ok(())
}

#[test]
fn stack_push_checks_every_push_destination_before_changing_any_branch() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let mirror = mirror_of(scope, &stack.checkout)?;
    let topic = remote_head(scope, "topic");
    let foreign = foreign_commit(scope, "topic");
    let output = stack.push()?;
    assert_eq!(scoped_git(&mirror, scope, &["rev-parse", "topic"]), topic);
    assert_eq!(remote_head(scope, "topic"), foreign);
    assert!(!output.status.success());
    assert!(!stack.fixture.stack_log().contains("gh-stack push "));
    Ok(())
}

#[test]
fn stack_push_keeps_a_commit_that_only_the_remote_holds() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let foreign = foreign_commit(scope, "topic");
    let output = stack.push()?;
    assert!(!output.status.success());
    assert_eq!(remote_head(scope, "topic"), foreign);
    let record = refusal(&output);
    let merge = format!("git switch --no-guess -- topic && git merge --no-edit {foreign}");
    assert_eq!(record["next"], merge);
    let object = scoped_git(&stack.checkout, scope, &["cat-file", "-t", &foreign]);
    assert_eq!(object, "commit");
    let heads = format!("topic: {} here, {foreign} on the remote", stack.heads[2].1);
    assert_eq!(record["evidence"], serde_json::json!([heads]));
    Ok(())
}

/// The sync that a lagging member needs would push over the foreign commit.
#[test]
fn stack_push_names_a_foreign_commit_before_a_lagging_member() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let foreign = foreign_commit(scope, "topic");
    commit_on(&stack, "parent");
    let output = stack.push()?;
    let merge = format!("git switch --no-guess -- topic && git merge --no-edit {foreign}");
    assert_eq!(refusal(&output)["next"], merge);
    assert_eq!(remote_head(scope, "topic"), foreign);
    Ok(())
}

#[test]
fn stack_push_publishes_a_merged_foreign_commit() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let foreign = foreign_commit(scope, "topic");
    let remote = scope.join("origin.git");
    let refused = stack.push()?;
    let merge = format!("git switch --no-guess -- topic && git merge --no-edit {foreign}");
    assert_eq!(refusal(&refused)["next"], merge);
    scoped_git(
        &stack.checkout,
        scope,
        &["switch", "--no-guess", "--", "topic"],
    );
    scoped_git(&stack.checkout, scope, &["merge", "--no-edit", &foreign]);
    let output = stack.push()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let merged = scoped_git(&remote, scope, &["rev-parse", "topic^2"]);
    assert_eq!(merged, foreign);
    Ok(())
}

#[test]
fn a_second_sync_names_every_unpublished_branch_and_fetches_the_foreign_commit() -> Result<()> {
    let stack = unpublished_restack()?;
    let foreign = foreign_commit(stack.fixture.directory.path(), "topic");
    let output = stack
        .fixture
        .stack_command(&stack.checkout, &stack.lease, &["sync"])?
        .output()?;
    let record = refusal(&output);
    let merge = format!("git switch --no-guess -- topic && git merge --no-edit {foreign}");
    assert_eq!(record["next"], merge);
    let unpublished = record["evidence"].as_array().context("evidence")?;
    assert_eq!(unpublished.len(), stack.heads.len());
    Ok(())
}

#[test]
fn stack_push_skips_a_queued_branch_without_a_local_ref() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let output = stack
        .fixture
        .stack_command(&stack.checkout, &stack.lease, &["push"])?
        .env(
            "GH_STACK_FIXTURE_MEMBERS",
            "parent=merged\nqueued-elsewhere=queued\ntopic",
        )
        .output()?;
    assert!(output.status.success());
    assert_eq!(remote_head(scope, "topic"), stack.heads[2].1);
    Ok(())
}

#[test]
fn stack_push_leaves_out_merged_and_queued_members() -> Result<()> {
    let stack = unpublished_restack()?;
    let scope = stack.fixture.directory.path();
    let left_out = ["parent", "prior-topic"].map(|branch| (branch, remote_head(scope, branch)));
    let output = stack
        .fixture
        .stack_command(&stack.checkout, &stack.lease, &["push"])?
        .env(
            "GH_STACK_FIXTURE_MEMBERS",
            "parent=merged\nprior-topic=queued\ntopic",
        )
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(remote_head(scope, "topic"), stack.heads[2].1);
    for (branch, head) in left_out {
        assert_eq!(remote_head(scope, branch), head);
    }
    Ok(())
}

#[test]
fn a_remote_branch_ahead_of_the_local_one_counts_as_published() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let scope = fixture.directory.path();
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let remote = scope.join("origin.git");
    scoped_git(&remote, scope, &["config", "user.useConfigOnly", "true"]);
    let settings = scoped_git(&remote, scope, &["config", "--local", "--list"]);
    assert!(settings.lines().any(|line| line == "user.name=Fixture"));
    let foreign = foreign_commit(scope, "topic");
    let log = ["log", "-1", "--format=%an <%ae>", &foreign];
    let author = scoped_git(&remote, scope, &log);
    assert_eq!(author, "Fixture <fixture@example.com>");
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .env("GH_STACK_FIXTURE_SKIP_FETCH", "1")
        .output()?;
    assert!(output.status.success());
    let object = scoped_git(&checkout, scope, &["cat-file", "-t", &foreign]);
    assert_eq!(object, "commit");
    assert!(!checkout.join(".git/FETCH_HEAD").exists());
    assert_eq!(remote_head(scope, "topic"), foreign);
    Ok(())
}

#[test]
fn stack_resolves_the_owner_installation_and_refuses_an_unexpected_version() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    fs::write(
        checkout.join("mise.toml"),
        "[tools]\n\"github:github/gh-stack\" = \"v0.0.1\"\n",
    )?;
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .env("GH_STACK_FIXTURE_VERSION", "0.0.1")
        .output()?;
    assert!(
        !output.status.success(),
        "a repository pin or PATH cannot choose gh-stack"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("version"));
    assert_eq!(fixture.stack_log(), "");
    let output = fixture
        .stack_command(&checkout, &lease, &["sync"])?
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn stack_merge_refuses_a_ready_member_without_its_own_open_issue_before_merging() -> Result<()> {
    for (issue, reported) in [(None, false), (Some(24), true), (Some(24), false)] {
        let fixture = Fixture::new(BODY)?;
        let (checkout, lease) =
            fixture.stack_checkout("https://github.com/34dipity/project.git")?;
        let parent = git(&checkout, &["rev-parse", "parent"])?;
        let top = git(&checkout, &["rev-parse", "HEAD"])?;
        let closed = format!("{BODY}\nCloses #23.\n");
        let body = issue.map_or_else(
            || BODY.to_owned(),
            |number| format!("{BODY}\nCloses #{number}.\n"),
        );
        let mut member: serde_json::Value = serde_json::from_str(
            read(17, &top, false, &body, PASSING, "CLEAN")
                .split_once('=')
                .unwrap()
                .1,
        )?;
        member["closingIssuesReferences"] = serde_json::json!(
            issue
                .filter(|_| reported)
                .map(|number| serde_json::json!({"number":number}))
                .into_iter()
                .collect::<Vec<_>>()
        );
        let mut merged = member.clone();
        merged["state"] = serde_json::json!("MERGED");
        merged["mergeStateStatus"] = serde_json::json!("MERGED");
        let views = format!(
            "{}\n{}\n{}\n17={member}\n17={member}\n17={merged}",
            read(5, &parent, false, &closed, PASSING, "CLEAN"),
            read(5, &parent, false, &closed, PASSING, "CLEAN"),
            read(5, &parent, false, &closed, PASSING, "MERGED")
        );
        let issues = [
            (23, "open"),
            (24, "closed"),
        ].map(|(number, state)| format!("repos/34dipity/project/issues/{number}={}", serde_json::json!({"number":number,"title":"Preserve edits","body":"Keep the input.","state":state,"html_url":format!("https://github.com/34dipity/project/issues/{number}")}))).join("\n");
        let output = fixture.stack_command(&checkout, &lease, &["merge", "--pr", "17", "--interval", "0"])?
            .env("GH_FIXTURE_LIST", r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"}]"#)
            .env("GH_FIXTURE_VIEWS", views)
            .env("GH_FIXTURE_ISSUES", issues)
            .env("GH_FIXTURE_ASYNC", r#"{"status":"merged","details":{"message":"merged"}}"#)
            .output()?;
        assert!(
            !output.status.success(),
            "a member without an open issue must refuse"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("stack member #17"), "{stderr}");
        if let Some(number) = issue {
            assert!(
                stderr.contains(&format!("#{number}: state closed")),
                "reported {reported}: {stderr}"
            );
        }
        assert_eq!(mutations(&fixture.log()?), Vec::<String>::new());
        assert!(!fixture.log()?.contains("/merge-async"));
    }
    Ok(())
}

#[test]
fn stack_merge_checks_three_members_own_issues_or_the_explicit_common_issue() -> Result<()> {
    // GitHub reports no closing reference for a PR whose base isn't the default branch, so upper members rely on their bodies.
    for (common, reported) in [(false, true), (true, true), (false, false), (true, false)] {
        let fixture = Fixture::new(BODY)?;
        let (checkout, lease) =
            fixture.stack_checkout("https://github.com/34dipity/project.git")?;
        let trunk = git(&checkout, &["rev-parse", "origin/main"])?;
        let parent = git(&checkout, &["rev-parse", "parent"])?;
        let middle = git(&checkout, &["rev-parse", "prior-topic"])?;
        let top = git(&checkout, &["rev-parse", "HEAD"])?;
        let mut views = Vec::new();
        for (pr, head, base, issue) in [
            (5, &parent, "main", 23),
            (11, &middle, "parent", 24),
            (17, &top, "prior-topic", 25),
        ] {
            let mut body = format!("{BODY}\nCloses #{issue}.\n");
            if common && issue != 23 {
                body.push_str("\nCloses #23.\n");
            }
            for state in ["CLEAN", "CLEAN", "MERGED"] {
                let response = read(pr, head, false, &body, PASSING, state);
                let mut document: serde_json::Value =
                    serde_json::from_str(response.split_once('=').unwrap().1)?;
                document["baseRefName"] = serde_json::json!(base);
                document["closingIssuesReferences"] = if reported || base == "main" {
                    serde_json::json!([{"number":issue}])
                } else {
                    serde_json::json!([])
                };
                views.push(format!("{pr}={document}"));
            }
        }
        let issues = [23, 24, 25].map(|number| format!("repos/34dipity/project/issues/{number}={}", serde_json::json!({"number":number,"title":"Preserve edits","body":"Keep the input.","state":"open","html_url":format!("https://github.com/34dipity/project/issues/{number}")}))).join("\n");
        let mut command = fixture.stack_command(
            &checkout,
            &lease,
            &["merge", "--pr", "17", "--interval", "0"],
        )?;
        command.env("GH_FIXTURE_LIST", r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":11,"headRefName":"prior-topic","baseRefName":"parent"},{"number":17,"headRefName":"topic","baseRefName":"prior-topic"}]"#)
            .env("GH_FIXTURE_VIEWS", views.join("\n"))
            .env("GH_FIXTURE_ISSUES", issues)
            .env("GH_FIXTURE_ASYNC", r#"{"status":"merged","details":{"message":"merged"}}"#)
            .env("GH_FIXTURE_BASES", format!("{parent}={trunk}\n{middle}={parent}\n{top}={middle}"))
            .env("GH_FIXTURE_ASSESSMENTS", fixture.assessment_records(&checkout, "34dipity/project", &[("parent", "origin/main"), ("prior-topic", "origin/parent"), ("HEAD", "prior-topic")])?);
        if common {
            command.args(["--issue", "23"]);
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "common {common}, reported {reported}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fixture.log()?;
        for number in [23, 24, 25] {
            assert_eq!(
                log.contains(&format!("\nrepos/34dipity/project/issues/{number}\n")),
                !common || number == 23,
                "common {common}, reported {reported}, issue {number}"
            );
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        for number in [5, 11, 17] {
            assert!(stdout.contains(&format!("#{number} merged")), "{stdout}");
        }
    }
    Ok(())
}

#[test]
fn a_common_issue_that_a_member_does_not_close_points_to_the_per_member_form() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let parent = git(&checkout, &["rev-parse", "parent"])?;
    let middle = git(&checkout, &["rev-parse", "prior-topic"])?;
    let top = git(&checkout, &["rev-parse", "HEAD"])?;
    let mut views = Vec::new();
    for (pr, head, base, issue) in [
        (5, &parent, "main", 23),
        (11, &middle, "parent", 24),
        (17, &top, "prior-topic", 25),
    ] {
        let body = format!("{BODY}\nCloses #{issue}.\n");
        let response = read(pr, head, false, &body, PASSING, "CLEAN");
        let mut document: serde_json::Value =
            serde_json::from_str(response.split_once('=').unwrap().1)?;
        document["baseRefName"] = serde_json::json!(base);
        document["closingIssuesReferences"] = serde_json::json!([{"number":issue}]);
        views.push(format!("{pr}={document}"));
    }
    let issues = [23, 24, 25].map(|number| format!("repos/34dipity/project/issues/{number}={}", serde_json::json!({"number":number,"title":"Preserve edits","body":"Keep the input.","state":"open","html_url":format!("https://github.com/34dipity/project/issues/{number}")}))).join("\n");
    let output = fixture
        .stack_command(
            &checkout,
            &lease,
            &["merge", "--pr", "17", "--interval", "0", "--issue", "25"],
        )?
        .env("GH_FIXTURE_LIST", r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":11,"headRefName":"prior-topic","baseRefName":"parent"},{"number":17,"headRefName":"topic","baseRefName":"prior-topic"}]"#)
        .env("GH_FIXTURE_VIEWS", views.join("\n"))
        .env("GH_FIXTURE_ISSUES", issues)
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("stack member #5 closes #23; omit --issue 25"),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn a_stack_merges_together_after_restacking_and_verifies_each_head() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let parent = git(&checkout, &["rev-parse", "parent"])?;
    let top = git(&checkout, &["rev-parse", "HEAD"])?;
    let stale = git(&checkout, &["rev-parse", "prior-topic"])?;
    let views = [
        read(5, &parent, false, &closed, PASSING, "BLOCKED"),
        read(5, &parent, false, &closed, PASSING, "BLOCKED"),
        read(5, &parent, false, &closed, PASSING, "BLOCKED"),
        read(5, &parent, false, &closed, PASSING, "BLOCKED"),
        read(5, &parent, false, &closed, PASSING, "MERGED"),
        read(17, &stale, false, &closed, PASSING, "BLOCKED"),
        read(17, &stale, false, &closed, PASSING, "BLOCKED"),
        read(17, &top, false, &closed, PASSING, "BLOCKED"),
        read(17, &top, false, &closed, PASSING, "MERGED"),
    ]
    .join("\n");
    let output = fixture
        .stack_command(&checkout, &lease, &["merge", "--pr", "17", "--interval", "0"])?
        .env(
            "GH_FIXTURE_LIST",
            r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"}]"#,
        )
        .env("GH_FIXTURE_VIEWS", views)
        .env("GH_FIXTURE_BEHIND", &stale)
        .env("GH_FIXTURE_ASYNC", r#"{"status":"merged","details":{"message":"merged"}}"#)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The address of the top pull request names one stack even on a trunk that more than one local stack shares.
    assert_eq!(
        fixture.stack_log(),
        "gh-stack checkout https://github.com/34dipity/project/pull/17 repo=34dipity/project leased=true notifier=1\n\
         gh-stack sync repo=34dipity/project leased=true notifier=1\n\
         gh-stack view --json repo=34dipity/project leased=false notifier=1\n"
    );
    assert_eq!(mutations(&fixture.log()?), Vec::<String>::new());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("#5 merged at {parent}"))
            && stdout.contains(&format!("#17 merged at {top}")),
        "{stdout}"
    );
    Ok(())
}

#[test]
fn a_stack_merge_stops_at_a_restack_it_cannot_publish() -> Result<()> {
    let closed = format!("{BODY}\nCloses #23.\n");
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let parent = git(&checkout, &["rev-parse", "parent"])?;
    let top = git(&checkout, &["rev-parse", "HEAD"])?;
    let heads = rebased_heads(&checkout, fixture.directory.path())?;
    refuse_pushes(&checkout)?;
    let arguments = ["merge", "--pr", "17", "--interval", "0", "--timeout", "0"];
    let output = fixture
        .stack_command(&checkout, &lease, &arguments)?
        .env("GH_STACK_FIXTURE_REWRITE", rewrites(&heads))
        .env(
            "GH_FIXTURE_LIST",
            r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"}]"#,
        )
        .env(
            "GH_FIXTURE_VIEWS",
            [
                read(5, &parent, false, &closed, PASSING, "BLOCKED"),
                read(17, &top, false, &closed, PASSING, "BLOCKED"),
            ]
            .join("\n"),
        )
        .env("GH_FIXTURE_BEHIND", &top)
        .output()?;
    assert_eq!(refusal(&output)["rule"], "pr.stack-publication");
    let topic = git(&checkout, &["rev-parse", "topic"])?;
    assert_ne!(topic, top);
    let records = fixture
        .directory
        .path()
        .join(".local/state/pr-workflow/assessments/34dipity__project");
    assert!(fs::read_dir(records)?.filter_map(Result::ok).any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(&format!("{topic}-"))
    }));
    Ok(())
}

#[test]
fn stack_merge_queue_tracks_every_member_until_the_whole_stack_finishes() -> Result<()> {
    for result in ["merged", "ejected", "head_changed", "timed_out"] {
        let fixture = Fixture::new(BODY)?;
        let (checkout, lease) =
            fixture.stack_checkout("https://github.com/34dipity/project.git")?;
        let parent = git(&checkout, &["rev-parse", "parent"])?;
        let top = git(&checkout, &["rev-parse", "HEAD"])?;
        let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
        let parent_final = match result {
            "ejected" => queue_read(5, &parent, "OPEN", false),
            "head_changed" => queue_read(5, &top, "OPEN", true),
            "timed_out" => queue_read(5, &parent, "OPEN", true),
            _ => queue_read(5, &parent, "MERGED", false),
        };
        let output = fixture.stack_command(&checkout, &lease, &["merge", "--pr", "17", "--interval", "0", "--timeout", if result == "timed_out" {"0"} else {"1"}])?
            .env("GH_FIXTURE_RULES", r#"[{"type":"merge_queue"}]"#)
            .env("GH_FIXTURE_LIST", r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"}]"#)
            .env("GH_FIXTURE_VIEWS", [read(5, &parent, false, &body, PASSING, "BLOCKED"), read(17, &top, false, &body, PASSING, "BLOCKED")].join("\n"))
            .env("GH_FIXTURE_QUEUE", [queue_read(5, &parent, "OPEN", true), parent_final, queue_read(17, &top, "OPEN", true), queue_read(17, &top, "MERGED", false)].join("\n"))
            .output()?;
        assert_eq!(
            output.status.success(),
            result == "merged",
            "{result}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("\"outcome\":\"{result}\"")),
            "{stdout}"
        );
        let log = fixture.log()?;
        assert!(log.contains(&format!("\"sha\":\"{top}\"")), "{log}");
        assert_eq!(log.matches("\n--method\nPUT\n").count(), 1);
    }
    Ok(())
}

#[test]
fn stack_restack_carries_an_unchanged_diff_and_waits_for_the_updated_checks() -> Result<()> {
    let fixture = Fixture::new(BODY)?;
    let (checkout, lease) = fixture.stack_checkout("https://github.com/34dipity/project.git")?;
    let mut command = fixture.stack_command(
        &checkout,
        &lease,
        &["merge", "--pr", "17", "--interval", "0"],
    )?;
    let parent = git(&checkout, &["rev-parse", "parent"])?;
    let old = git(&checkout, &["rev-parse", "HEAD"])?;
    let tree = git(&checkout, &["rev-parse", "HEAD^{tree}"])?;
    let new = git(
        &checkout,
        &["commit-tree", &tree, "-p", &parent, "-m", "restacked head"],
    )?;
    let body = Fixture::normalized_body(&format!("{BODY}\nCloses #23.\n"));
    let output = command
        .env("GH_FIXTURE_LIST", r#"[{"number":5,"headRefName":"parent","baseRefName":"main"},{"number":17,"headRefName":"topic","baseRefName":"parent"}]"#)
        .env("GH_FIXTURE_BEHIND", &old)
        .env("GH_FIXTURE_ASYNC", r#"{"status":"merged","details":{"message":"merged"}}"#)
        .env("GH_FIXTURE_VIEWS", [
            read(5, &parent, false, &body, PASSING, "BLOCKED"),
            read(5, &parent, false, &body, PASSING, "BLOCKED"),
            read(5, &parent, false, &body, PASSING, "BLOCKED"),
            read(5, &parent, false, &body, PASSING, "MERGED"),
            read(17, &old, false, &body, PASSING, "BLOCKED"),
            read(17, &old, false, &body, PASSING, "BLOCKED"),
            read(17, &new, false, &body, r#"[{"status":"IN_PROGRESS","conclusion":null}]"#, "BLOCKED"),
            read(17, &new, false, &body, PASSING, "BLOCKED"),
            read(17, &new, false, &body, PASSING, "MERGED"),
        ].join("\n")).output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fixture.stack_log().matches("gh-stack sync ").count(), 1);
    assert!(fixture.log()?.contains(&format!("\"sha\":\"{new}\"")));
    Ok(())
}

/// pr-workflow and dotguard agree on the variable and file of the stack lease.
#[test]
fn the_stack_lease_names_match_dotguard() -> Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let guard = fs::read_to_string(root.join("crates/dotguard/src/stack.rs"))?;
    let workflow = fs::read_to_string(root.join("crates/pr-workflow/src/lib.rs"))?;
    for (guard_line, workflow_line) in [
        (
            "pub const TOKEN: &str = \"DOTGUARD_STACK\";",
            "const STACK_TOKEN: &str = \"DOTGUARD_STACK\";",
        ),
        (
            "pub const LEASE: &str = \"dotguard-stack.lease\";",
            "const STACK_LEASE: &str = \"dotguard-stack.lease\";",
        ),
    ] {
        assert!(guard.contains(guard_line), "{guard_line}");
        assert!(workflow.contains(workflow_line), "{workflow_line}");
    }
    Ok(())
}
