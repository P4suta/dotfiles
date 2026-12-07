//! Each enforcement point refuses a fixture repository with an unowned shape and admits it once its owner exists.

use anyhow::{Context, Result, ensure};
use dotfiles::assure::{self, Catalog, Kind};
use dotfiles::refusal::Refusal;
use dotfiles::shape_rules::{Cause, Verdict};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Output, Stdio};

#[path = "../../dotguard/tests/support/fixture_git.rs"]
mod fixture_git;

#[path = "../../../xtask/tests/support/incident_fixture.rs"]
mod incident_fixture;

#[path = "support/catalog.rs"]
mod hook_catalog;

#[path = "support/configuration.rs"]
mod configuration;

fn catalog() -> Result<Catalog> {
    assure::catalog(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../home/dot_config/assure/shapes.toml"),
    )
}

#[test]
fn adr_gates_preserve_untouched_history_and_refuse_an_oversize_change() -> Result<()> {
    let fixture = Fixture::new()?;
    let record = "docs/adr/bound-the-retry-queue.md";
    fixture.write(record, &"Historical detail.\n".repeat(200))?;
    fixture.commit("historical decision")?;
    let catalog = fixture.catalog()?;
    assert!(
        assure::stop(&fixture.root, &catalog)?
            .refusal(&catalog)
            .is_none()
    );
    fixture.write(record, &"Changed detail.\n".repeat(201))?;
    let error = assure::stop(&fixture.root, &catalog).unwrap_err();
    assert!(
        error
            .downcast_ref::<Refusal>()
            .unwrap()
            .text()
            .contains("ADR.WordBudget"),
        "{error:#}"
    );
    fixture.stage()?;
    let error = assure::commit(&fixture.root, &catalog).unwrap_err();
    assert!(
        error
            .downcast_ref::<Refusal>()
            .unwrap()
            .text()
            .contains("ADR.WordBudget"),
        "{error:#}"
    );
    fixture.commit("changed decision")?;
    let base = fixture.git(&["rev-parse", "HEAD^"])?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    let error = assure::ready(&fixture.root, &catalog, &base, &head).unwrap_err();
    assert!(
        error
            .downcast_ref::<Refusal>()
            .unwrap()
            .text()
            .contains("ADR.WordBudget"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn inherited_merge_adrs_are_unchanged_at_commit_and_stop() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.git(&["switch", "--quiet", "-c", "incoming"])?;
    let path = "docs/adr/bound-the-queue.md";
    fixture.write(path, &"Historical detail.\n".repeat(201))?;
    fixture.commit("historical decision")?;
    fixture.git(&["switch", "--quiet", "main"])?;
    fixture.write("README.md", "Topic documentation.\n")?;
    fixture.commit("topic")?;
    fixture.git(&["merge", "--no-commit", "--no-ff", "incoming"])?;
    assert!(assure::commit(&fixture.root, &catalog).is_ok());
    assert!(
        assure::stop(&fixture.root, &catalog)?
            .refusal(&catalog)
            .is_none()
    );
    fixture.write(path, &"Edited historical detail.\n".repeat(201))?;
    fixture.stage()?;
    assert!(assure::commit(&fixture.root, &catalog).is_err());
    assert!(assure::stop(&fixture.root, &catalog).is_err());
    Ok(())
}

#[test]
fn adr_stop_hook_returns_a_block_and_external_repositories_keep_their_rules() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write("docs/adr/queue.md", &"Unnecessary detail.\n".repeat(201))?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    let output = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["decision"], "block", "{response}");
    assert!(
        response["reason"]
            .as_str()
            .unwrap()
            .contains("ADR.WordBudget"),
        "{response}"
    );
    fixture.git(&[
        "remote",
        "set-url",
        "origin",
        "https://github.com/example/fixture.git",
    ])?;
    let output = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout)?,
        serde_json::json!({})
    );
    Ok(())
}

#[test]
fn managed_reply_retains_adr_content_without_an_optional_catalog_or_request() -> Result<()> {
    let fixture = Fixture::new()?;
    let home = fixture.scope.path().join("home");
    configuration::copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../home/dot_config/prose"),
        &home.join(".config/prose"),
    )?;
    let path = "docs/adr/bound-the-queue.md";
    let valid = "# Bound the queue\n\n## Context\nRequests can exhaust memory.\n\n## Decision\nRetain one request.\n\n## Alternatives\nAn unlimited queue can exhaust memory.\n\n## Consequences\nOlder requests are lost.\n\n## Confirmation\nCheck the queue bound.\n";
    for source in [
        "Detail.\n".repeat(201),
        valid.replace("Retain one request.", ""),
    ] {
        fixture.write(path, &source)?;
        let output = fixture.agent(&home, &["assure", "reply"], &serde_json::json!({}))?;
        ensure!(output.status.success(), "{output:?}");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(reply["decision"], "block", "{reply}");
        assert!(
            reply["reason"].as_str().unwrap().contains("ADR."),
            "{reply}"
        );
    }
    fixture.write(path, valid)?;
    let output = fixture.agent(&home, &["assure", "reply"], &serde_json::json!({}))?;
    ensure!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout)?,
        serde_json::json!({})
    );
    assert!(!home.join(".config/assure").exists());
    assert!(!home.join(".local/state/dotfiles/answers").exists());
    Ok(())
}

struct Fixture {
    scope: tempfile::TempDir,
    root: std::path::PathBuf,
    config: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let fixture = Self::unborn()?;
        fixture.write("README.md", "fixture\n")?;
        fixture.commit("start")?;
        Ok(fixture)
    }

    fn unborn() -> Result<Self> {
        let scope = incident_fixture::scope()?;
        let config = scope.path().join("gitconfig");
        fs::write(
            &config,
            "[user]\n\tname = Fixture\n\temail = fixture@example.com\n[commit]\n\tgpgsign = false\n[init]\n\tdefaultBranch = main\n",
        )?;
        let root = scope.path().join("repository with 'quotes'");
        fs::create_dir(&root)?;
        let fixture = Self {
            scope,
            root,
            config,
        };
        fixture.git(&["init", "--quiet"])?;
        fixture.git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/P4suta/fixture.git",
        ])?;
        Ok(fixture)
    }

    fn git(&self, arguments: &[&str]) -> Result<String> {
        let output = fixture_git::command("git", &self.config)
            .current_dir(&self.root)
            .args(arguments)
            .output()?;
        ensure!(
            output.status.success(),
            "git {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    fn write(&self, path: &str, text: &str) -> Result<()> {
        let path = self.root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
        Ok(())
    }

    fn catalog(&self) -> Result<Catalog> {
        let mut catalog = catalog()?;
        if let Some(anti) = &mut catalog.anti_patterns {
            anti.config = catalog
                .directory
                .join(&anti.config)
                .to_string_lossy()
                .into_owned();
        }
        catalog.directory = self.scope.path().join("assure");
        Ok(catalog)
    }

    fn owners(&self, text: &str) -> Result<std::path::PathBuf> {
        let path = self
            .scope
            .path()
            .join("assure")
            .join("repos")
            .join("p4suta__fixture.toml");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, text)?;
        Ok(path)
    }

    fn stage(&self) -> Result<()> {
        self.git(&["add", "--all"]).map(drop)
    }

    fn agent(&self, home: &Path, arguments: &[&str], input: &serde_json::Value) -> Result<Output> {
        let mut child = fixture_git::command(env!("CARGO_BIN_EXE_dotfiles"), &self.config)
            .current_dir(&self.root)
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env(
                "PROSE_CONFIG",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../home/dot_config/prose"),
            )
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(input)?)?;
        let output = child.wait_with_output()?;
        Ok(output)
    }

    /// Records the working tree as a commit without the machine hooks, as an older repository would hold it.
    fn commit(&self, message: &str) -> Result<String> {
        self.stage()?;
        self.git(&["commit", "--quiet", "--allow-empty", "-m", message])?;
        self.git(&["rev-parse", "HEAD"])
    }
}

fn rule(result: Result<()>) -> Option<String> {
    result
        .err()
        .map(|error| match error.downcast_ref::<Refusal>() {
            Some(refusal) => refusal.rule.clone(),
            None => format!("not a refusal: {error:#}"),
        })
}

fn emitted_rule(result: Result<()>) -> Option<String> {
    if let Err(error) = &result
        && let Some(refusal) = error.downcast_ref::<Refusal>()
    {
        refusal.emit();
    }
    rule(result)
}

const PARSER: &str = "pub fn parse(text: &str) -> Option<u8> {\n    text.parse().ok()\n}\n";
const TARGET: &str = "#![no_main]\nlibfuzzer_sys::fuzz_target!(|data: &[u8]| {});\n";
const OWNERS: &str =
    "[[owner]]\nshape = \"parser\"\npath = \"src/lib.rs\"\nby = \"fuzz/fuzz_targets/parse.rs\"\n";

fn assert_cross_family_overlap_refused(fixture: &Fixture, home: &Path) -> Result<()> {
    use sha2::{Digest, Sha256};
    let content = fs::read(fixture.root.join("vendor/publisher/src/lib.rs"))?;
    let digest = platform::build_inputs::hex(&Sha256::digest(&content));
    fixture.write(
        "publisher.sha256",
        &format!("{digest}  vendor/publisher/src/lib.rs\n"),
    )?;
    let registry = home.join(".config/dotfiles/upstream.json");
    let before = fs::read(&registry)?;
    let overlapping = fixture.agent(
        home,
        &[
            "upstream",
            "register-files",
            "--directory",
            "vendor/publisher/src",
            "--manifest",
            "publisher.sha256",
            "--origin",
            "https://example.com/publisher",
        ],
        &serde_json::json!({}),
    )?;
    assert!(!overlapping.status.success(), "{overlapping:?}");
    assert!(String::from_utf8_lossy(&overlapping.stderr).contains("overlap"));
    assert_eq!(fs::read(registry)?, before);
    Ok(())
}

fn assert_registered_catalog_keeps_non_git_lint(fixture: &Fixture, home: &Path) -> Result<()> {
    let root = fixture.scope.path().join("plain project");
    fs::create_dir(&root)?;
    fs::create_dir(root.join(".git"))?;
    fs::write(root.join("ruff.toml"), "line-length = 88\n")?;
    let event = serde_json::json!({
        "tool_name": "Write", "cwd": root, "tool_input": {"file_path": "probe.py"}
    });
    fs::write(root.join("probe.py"), "import os\n")?;
    let blocked = fixture.agent(home, &["lint-hook"], &event)?;
    assert!(
        String::from_utf8_lossy(&blocked.stdout).contains("F401"),
        "{blocked:?}"
    );
    fs::write(
        root.join("probe.py"),
        "# Copyright (c) 2026 Fixture.\n\"\"\"A checked fixture module.\"\"\"\n",
    )?;
    let clean = fixture.agent(home, &["lint-hook"], &event)?;
    assert!(clean.status.success(), "{clean:?}");
    assert!(
        !String::from_utf8_lossy(&clean.stdout).contains("block"),
        "{clean:?}"
    );
    Ok(())
}

fn assert_corrupted_registration_blocks_lint(
    fixture: &Fixture,
    home: &Path,
    archive_path: &str,
) -> Result<()> {
    fs::write(fixture.root.join(archive_path), b"changed archive")?;
    let event = serde_json::json!({
        "tool_name": "Write", "cwd": fixture.root,
        "tool_input": {"file_path": "vendor/publisher/src/lib.rs"}
    });
    let corrupted = fixture.agent(home, &["lint-hook"], &event)?;
    assert!(
        String::from_utf8_lossy(&corrupted.stdout).contains("upstream archive identity changed"),
        "{corrupted:?}"
    );
    fs::write(
        home.join(".config/dotfiles/upstream.json"),
        b"invalid registry",
    )?;
    let malformed = fixture.agent(home, &["lint-hook"], &event)?;
    assert!(
        String::from_utf8_lossy(&malformed.stdout).contains("block"),
        "{malformed:?}"
    );
    Ok(())
}

#[test]
fn registered_upstream_preserves_original_findings_but_rejects_local_additions() -> Result<()> {
    check_registered_archive("vendor/publisher/upstream.crate")
}

#[test]
fn a_repository_relative_archive_preserves_staged_publisher_comments() -> Result<()> {
    check_registered_archive("vendor/archives/publisher.crate")
}

#[test]
#[ignore = "requires the reviewed str0m 0.25.0 source archive"]
fn the_reviewed_str0m_archive_registers_from_a_sibling_path_and_keeps_publisher_comments()
-> Result<()> {
    use std::io::Read as _;
    const ARCHIVE: &str = "vendor/archives/str0m-0.25.0.crate";
    const LIBRARY: &str = "vendor/str0m/src/lib.rs";
    const BLOCK: &str = r#""decision":"block""#;
    let bytes = fs::read(
        std::env::var_os("DOTFILES_TEST_STR0M_ARCHIVE")
            .context("supply the reviewed str0m 0.25.0 archive")?,
    )?;
    let mut library = Vec::new();
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice())).entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() == Path::new("str0m-0.25.0/src/lib.rs") {
            entry.read_to_end(&mut library)?;
        }
    }
    ensure!(
        String::from_utf8(library.clone())?.contains("//!"),
        "the str0m library has no publisher comments"
    );
    let fixture = Fixture::unborn()?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    fixture.write(LIBRARY, &String::from_utf8(library.clone())?)?;
    fs::create_dir_all(fixture.root.join("vendor/archives"))?;
    fs::write(fixture.root.join(ARCHIVE), &bytes)?;
    fixture.stage()?;
    let blocked = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        String::from_utf8_lossy(&blocked.stdout).contains(BLOCK),
        "{blocked:?}"
    );
    let undecided = fixture.agent(
        &home,
        &["upstream", "tidy", "--staged", LIBRARY],
        &serde_json::json!({}),
    )?;
    assert!(!undecided.status.success(), "{undecided:?}");
    let registered = fixture.agent(
        &home,
        &[
            "upstream",
            "register-archive",
            "--directory",
            "vendor/str0m",
            "--archive",
            ARCHIVE,
            "--prefix",
            "str0m-0.25.0",
            "--sha256",
            "357c7e453c033c8bb59e912312f9f9ff07c2a9ce7268bcb94f0c828a5b47e58f",
            "--origin",
            "https://static.crates.io/crates/str0m/str0m-0.25.0.crate",
        ],
        &serde_json::json!({}),
    )?;
    assert!(registered.status.success(), "{registered:?}");
    let admitted = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        admitted.status.success() && !String::from_utf8_lossy(&admitted.stdout).contains(BLOCK),
        "{admitted:?}"
    );
    let tidy = fixture.agent(
        &home,
        &["upstream", "tidy", "--staged", LIBRARY],
        &serde_json::json!({}),
    )?;
    assert!(tidy.status.success(), "{tidy:?}");
    assert_eq!(fs::read(fixture.root.join(LIBRARY))?, library);
    Ok(())
}

fn check_registered_archive(archive_path: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let fixture = Fixture::unborn()?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    let original = format!("// Publisher first. Publisher second.\n{PARSER}");
    fixture.write("vendor/publisher/src/lib.rs", &original)?;
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(u64::try_from(original.len())?);
    header.set_mode(0o644);
    header.set_cksum();
    archive.append_data(
        &mut header,
        "publisher-1.0.0/src/lib.rs",
        original.as_bytes(),
    )?;
    let bytes = archive.into_inner()?.finish()?;
    let archive_file = fixture.root.join(archive_path);
    fs::create_dir_all(archive_file.parent().unwrap())?;
    fs::write(archive_file, &bytes)?;
    fixture.stage()?;
    let denied = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        String::from_utf8_lossy(&denied.stdout).contains("parser has no owner"),
        "{denied:?}"
    );
    let digest = platform::build_inputs::hex(&Sha256::digest(&bytes));
    let registered = fixture.agent(
        &home,
        &[
            "upstream",
            "register-archive",
            "--directory",
            "vendor/publisher",
            "--archive",
            archive_path,
            "--prefix",
            "publisher-1.0.0",
            "--sha256",
            &digest,
            "--origin",
            "https://crates.io/crates/publisher/1.0.0",
        ],
        &serde_json::json!({}),
    )?;
    assert!(registered.status.success(), "{registered:?}");
    assert_registered_catalog_keeps_non_git_lint(&fixture, &home)?;
    assert_cross_family_overlap_refused(&fixture, &home)?;
    let admitted = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(admitted.status.success(), "{admitted:?}");
    assert!(
        !String::from_utf8_lossy(&admitted.stdout).contains("parser has no owner"),
        "{admitted:?}"
    );
    let tidy = fixture.agent(
        &home,
        &[
            "upstream",
            "tidy",
            "--staged",
            "vendor/publisher/src/lib.rs",
        ],
        &serde_json::json!({}),
    )?;
    assert!(tidy.status.success(), "{tidy:?}");
    assert_eq!(
        fs::read_to_string(fixture.root.join("vendor/publisher/src/lib.rs"))?,
        original
    );
    fixture.write(
        "vendor/publisher/src/lib.rs",
        &original.replace("text.parse().ok()", "None"),
    )?;
    fixture.stage()?;
    let changed_parser = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        String::from_utf8_lossy(&changed_parser.stdout).contains("parser has no owner"),
        "{changed_parser:?}"
    );
    fixture.write(
        "vendor/publisher/src/lib.rs",
        &format!(
            "{original}\n{}",
            PARSER.replace("pub fn parse", "pub fn decode")
        ),
    )?;
    fixture.stage()?;
    let denied = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        String::from_utf8_lossy(&denied.stdout).contains("parser has no owner"),
        "{denied:?}"
    );
    assert_corrupted_registration_blocks_lint(&fixture, &home, archive_path)?;
    Ok(())
}

#[test]
fn preserved_members_accept_uppercase_digests_without_admitting_changed_bytes() -> Result<()> {
    use sha2::{Digest, Sha256};
    let fixture = Fixture::unborn()?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    let path = "vendor/publisher/src/lib.rs";
    fixture.write(path, PARSER)?;
    let digest = platform::build_inputs::hex(&Sha256::digest(PARSER.as_bytes()));
    fixture.write(
        "publisher.sha256",
        &format!("{}  {path}\n", digest.to_ascii_uppercase()),
    )?;
    fixture.stage()?;
    let registered = fixture.agent(
        &home,
        &[
            "upstream",
            "register-files",
            "--directory",
            "vendor/publisher",
            "--manifest",
            "publisher.sha256",
            "--origin",
            "https://example.com/publisher",
        ],
        &serde_json::json!({}),
    )?;
    assert!(registered.status.success(), "{registered:?}");
    let admitted = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&admitted.stdout)?,
        serde_json::json!({})
    );
    fixture.write(path, &PARSER.replace("text.parse().ok()", "None"))?;
    fixture.stage()?;
    let changed = fixture.agent(&home, &["assure", "stop"], &serde_json::json!({}))?;
    assert!(
        String::from_utf8_lossy(&changed.stdout).contains("parser has no owner"),
        "{changed:?}"
    );
    Ok(())
}

#[test]
fn managed_requests_ignore_existing_work_and_still_refuse_changed_gaps() -> Result<()> {
    for unborn in [false, true] {
        let fixture = if unborn {
            Fixture::unborn()?
        } else {
            Fixture::new()?
        };
        fixture.write("README.md", "already staged\n")?;
        fixture.write("ignored/lib.rs", PARSER)?;
        fixture.stage()?;
        fixture.write(".gitignore", "ignored/\n")?;
        fixture.write("ignored/extra.rs", PARSER)?;
        fixture.write("README.md", "already unstaged\n")?;
        fixture.write("src/lib.rs", PARSER)?;
        let home = fixture.scope.path().join("home");
        hook_catalog::install(&home)?;
        let index = fixture.git(&["ls-files", "--stage"])?;
        let index_path = fixture
            .root
            .join(fixture.git(&["rev-parse", "--git-path", "index"])?);
        let index_bytes = fs::read(&index_path)?;
        let head = assure::resolve(&fixture.root, "HEAD")?;
        let request = serde_json::json!({
            "session_id":"request-scope", "prompt":"Discuss a domain name", "cwd":fixture.root
        });
        let begin = || -> Result<()> {
            let output = fixture.agent(&home, &["answer", "begin"], &request)?;
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("Before completing"),
                "{output:?}"
            );
            Ok(())
        };
        let stop = |reply: &str| -> Result<serde_json::Value> {
            let input = serde_json::json!({
                "session_id":"request-scope", "last_assistant_message":reply
            });
            let output = fixture.agent(
                &home,
                &["assure", "stop", "--reply-language", "Japanese"],
                &input,
            )?;
            ensure!(
                output.status.success(),
                "assure stop failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(serde_json::from_slice(&output.stdout)?)
        };
        assert!(
            stop("確認しました。")?["reason"]
                .as_str()
                .unwrap()
                .contains("assure.added")
        );
        begin()?;
        assert_eq!(fixture.git(&["ls-files", "--stage"])?, index);
        assert_eq!(fs::read(&index_path)?, index_bytes);
        assert_eq!(assure::resolve(&fixture.root, "HEAD")?, head);
        assert_eq!(stop("確認しました。")?, serde_json::json!({}));
        assert_eq!(stop("The work is complete.")?["decision"], "block");
        fixture.write("ignored/extra.rs", &PARSER.replace("parse", "parse_extra"))?;
        fixture.write("README.md", "changed during the request\n")?;
        assert_eq!(stop("確認しました。")?, serde_json::json!({}));
        fixture.write("src/lib.rs", &PARSER.replace("text.parse().ok()", "None"))?;
        let touched = stop("確認しました。")?;
        assert_eq!(touched["decision"], "block", "{touched}");
        assert!(
            touched["reason"]
                .as_str()
                .unwrap()
                .contains("assure.touched"),
            "{touched}"
        );
        fixture.write("src/extra.rs", PARSER)?;
        let added = stop("確認しました。")?;
        assert!(
            added["reason"].as_str().unwrap().contains("assure.added"),
            "{added}"
        );
        begin()?;
        assert_eq!(stop("確認しました。")?, serde_json::json!({}));
    }
    Ok(())
}

#[test]
fn a_clean_filter_cannot_hide_a_parser_added_during_a_request() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write(".gitattributes", "*.rs filter=pointer\n")?;
    fixture.git(&["config", "filter.pointer.clean", "printf pointer"])?;
    fixture.git(&["config", "filter.pointer.smudge", "cat"])?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    let request = serde_json::json!({
        "session_id":"filtered", "prompt":"Add a parser", "cwd":fixture.root
    });
    fixture.agent(&home, &["answer", "begin"], &request)?;
    fixture.write("src/lib.rs", PARSER)?;
    let input = serde_json::json!({"session_id":"filtered"});
    let output = fixture.agent(&home, &["assure", "stop"], &input)?;
    let blocked: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert!(
        blocked["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("parser has no owner")),
        "{blocked}"
    );
    Ok(())
}

#[test]
fn request_baselines_refuse_missing_objects_and_do_not_exempt_other_repositories() -> Result<()> {
    let fixture = Fixture::unborn()?;
    let other = Fixture::new()?;
    let home = fixture.scope.path().join("home");
    hook_catalog::install(&home)?;
    let request = serde_json::json!({
        "session_id":"repository-scope", "prompt":"Discuss a name", "cwd":fixture.root
    });
    let begun = fixture.agent(&home, &["answer", "begin"], &request)?;
    assert!(String::from_utf8_lossy(&begun.stdout).contains("Before completing"));
    other.write("src/lib.rs", PARSER)?;
    let input = serde_json::json!({"session_id":"repository-scope"});
    let output = other.agent(&home, &["assure", "stop"], &input)?;
    let blocked: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert!(blocked["reason"].as_str().unwrap().contains("assure.added"));

    let requests = home.join(".local/state/dotfiles/answers");
    let record = fs::read_dir(requests)?
        .next()
        .unwrap()?
        .path()
        .join("request.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&record)?)?;
    for (commit, diagnostic) in [
        ("HEAD", "invalid answer assurance baseline commit"),
        (
            "ffffffffffffffffffffffffffffffffffffffff",
            "comparison base is missing",
        ),
    ] {
        state["assurance"]["commit"] = serde_json::json!(commit);
        fs::write(&record, serde_json::to_vec(&state)?)?;
        let failed = fixture.agent(&home, &["assure", "stop"], &input)?;
        assert!(!failed.status.success(), "{failed:?}");
        assert!(
            String::from_utf8_lossy(&failed.stderr).contains(diagnostic),
            "{failed:?}"
        );
    }
    Ok(())
}

#[test]
fn an_unowned_parser_is_refused_at_every_point_and_admitted_once_its_fuzz_target_and_corpus_exist()
-> Result<()> {
    if incident_fixture::run(
        "an_unowned_parser_is_refused_at_every_point_and_admitted_once_its_fuzz_target_and_corpus_exist",
    )? {
        return Ok(());
    }
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    let base = fixture.git(&["rev-parse", "HEAD"])?;

    fixture.write("src/lib.rs", PARSER)?;
    let report = assure::start(root, &catalog)?.unwrap_or_default();
    assert!(
        report.contains("src/lib.rs:1: parser has no owner"),
        "{report}"
    );
    assert!(report.contains("fuzz/fuzz_targets"), "{report}");
    let stopped = assure::stop(root, &catalog)?;
    assert_eq!(stopped.verdict, Verdict::Added);
    let response = assure::stop_response(
        stopped
            .refusal(&catalog)
            .map(|refusal| refusal.text())
            .as_deref(),
        false,
    );
    assert_eq!(response["decision"], "block");
    assert_eq!(assure::stop_response(Some("gap"), true)["continue"], false);
    fixture.stage()?;
    assert_eq!(
        emitted_rule(assure::commit(root, &catalog)).as_deref(),
        Some("assure.added")
    );

    fixture.write(OWNERS_PATH, OWNERS)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.stage()?;
    let broken = assure::stop(root, &catalog)?;
    assert_eq!(broken.verdict, Verdict::Added);
    assert_eq!(
        broken.gaps.first().map(|gap| gap.kind.clone()),
        Some(Kind::Shape(Cause::BrokenOwner))
    );
    assert_eq!(
        emitted_rule(assure::commit(root, &catalog)).as_deref(),
        Some("assure.added")
    );

    fixture.write("fuzz/corpus/parse/seed", "7")?;
    fixture.stage()?;
    assert_eq!(emitted_rule(assure::commit(root, &catalog)), None);
    assert_eq!(assure::stop(root, &catalog)?.verdict, Verdict::Admit);
    assert_eq!(assure::start(root, &catalog)?, None);
    let owned = fixture.commit("own the parser")?;

    let push = |from: &str, to: &str| format!("refs/heads/main {to} refs/heads/main {from}\n");
    assert_eq!(
        emitted_rule(assure::push(
            root,
            &catalog,
            "origin",
            push(&base, &owned).as_bytes()
        )),
        None
    );
    fixture.git(&["update-ref", "refs/remotes/origin/main", &base])?;
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &base, &owned)),
        None
    );

    fixture.write("src/other.rs", PARSER)?;
    let unowned = fixture.commit("add a second parser")?;
    assert_eq!(
        emitted_rule(assure::push(
            root,
            &catalog,
            "origin",
            push(&owned, &unowned).as_bytes()
        ))
        .as_deref(),
        Some("assure.added")
    );
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &base, &unowned)).as_deref(),
        Some("assure.added")
    );
    incident_fixture::preserve(fixture.scope);
    Ok(())
}

const OWNERS_PATH: &str = "assure.toml";

#[test]
fn owner_inputs_bind_absent_and_local_maps_to_their_current_bytes() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let absent = BTreeSet::from(["owner map: no owner map; sha256=absent".to_owned()]);
    assert_eq!(assure::stop(&fixture.root, &catalog)?.inputs.owners, absent);

    let path = fixture.owners("")?;
    for (text, sha256) in [
        (
            "",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "\n",
            "01ba4719c80b6fe911b091a7c05124b64eeece964e09c058ef8f9805daca546b",
        ),
        (
            "",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
    ] {
        fs::write(&path, text)?;
        let outcome = assure::stop(&fixture.root, &catalog)?;
        assert_eq!(outcome.verdict, Verdict::Admit);
        assert_eq!(
            outcome.inputs.owners,
            BTreeSet::from([format!("owner map: {}; sha256={sha256}", path.display())])
        );
    }

    fs::remove_file(&path)?;
    assert_eq!(assure::stop(&fixture.root, &catalog)?.inputs.owners, absent);
    Ok(())
}

#[test]
fn an_owner_side_map_takes_precedence_over_every_project_revision() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "7")?;
    fixture.write(OWNERS_PATH, "invalid project configuration")?;
    fixture.commit("legacy configuration")?;
    fixture.owners(OWNERS)?;
    fixture.write("src/lib.rs", &format!("{PARSER}// changed\n"))?;
    fixture.stage()?;
    assert_eq!(
        assure::stop(&fixture.root, &catalog)?.verdict,
        Verdict::Admit
    );
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    Ok(())
}

#[test]
fn an_untracked_project_map_cannot_own_a_shape() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "7")?;
    fixture.write(OWNERS_PATH, OWNERS)?;
    assert_eq!(
        assure::stop(&fixture.root, &catalog)?.verdict,
        Verdict::Added
    );
    Ok(())
}

#[test]
fn deleting_a_legacy_map_without_migrating_cannot_hide_new_gaps() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "7")?;
    fixture.write(OWNERS_PATH, OWNERS)?;
    fixture.commit("owned parser")?;
    fixture.git(&["rm", "--", OWNERS_PATH])?;
    assert_eq!(
        rule(assure::commit(&fixture.root, &catalog)).as_deref(),
        Some("assure.added")
    );
    Ok(())
}

#[test]
fn ready_uses_the_explicit_commit_even_when_remote_tracking_refs_disagree() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let base = fixture.git(&["rev-parse", "HEAD"])?;
    fixture.write("src/lib.rs", PARSER)?;
    let head = fixture.commit("add an unowned parser")?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &head])?;
    let refuse = || -> Result<Refusal> {
        Ok(assure::ready(&fixture.root, &catalog, &base, &head)
            .unwrap_err()
            .downcast::<Refusal>()
            .unwrap())
    };
    let first = refuse()?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &base])?;
    assert_eq!(first, refuse()?);
    assert_eq!(first.rule, "assure.added");
    assert!(first.cause.contains("user's local catalog"));
    let evidence = first.evidence.join("\n");
    assert!(evidence.contains(&format!("base={base}")), "{evidence}");
    assert!(
        evidence.contains(&format!("sha256={}", catalog.sha256)),
        "{evidence}"
    );
    assert!(
        evidence.contains(&format!("version={}", catalog.version)),
        "{evidence}"
    );
    Ok(())
}

#[test]
fn a_tracked_map_migrates_with_the_printed_command_and_is_never_read_again() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "7")?;
    fixture.write(OWNERS_PATH, OWNERS)?;
    let head = fixture.commit("tracked owner map")?;
    let before = assure::stop(&fixture.root, &catalog)?;
    assert_eq!(before.verdict, Verdict::Admit);
    assert_eq!(before.inputs.base.as_deref(), Some(head.as_str()));
    let command = before.migration.expect("migration command");
    let path = assure::owner_path(&fixture.root, &catalog)?.unwrap();
    assert!(command.contains(&path.to_string_lossy().to_string()));
    let shell = if cfg!(windows) { "pwsh.exe" } else { "sh" };
    let arguments = if cfg!(windows) {
        vec!["-NoProfile", "-Command", &command]
    } else {
        vec!["-c", &command]
    };
    let output = fixture_git::command(shell, &fixture.config)
        .args(arguments)
        .output()?;
    ensure!(
        output.status.success(),
        "migration failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(&path)?, OWNERS);
    assert!(!fixture.root.join(OWNERS_PATH).exists());
    assert_eq!(fixture.git(&["ls-files", "--", OWNERS_PATH])?, "");
    fixture.write(OWNERS_PATH, "malformed untracked project map")?;
    fixture.write("src/lib.rs", &format!("{PARSER}// changed\n"))?;
    let after = assure::stop(&fixture.root, &catalog)?;
    assert_eq!(after.verdict, Verdict::Admit);
    assert!(after.migration.is_none());
    assert_eq!(after.inputs.owners.len(), 1);
    assert!(
        after
            .inputs
            .owners
            .iter()
            .all(|input| input.contains(&path.to_string_lossy().to_string())
                && input.contains("sha256="))
    );
    Ok(())
}

#[test]
fn a_malformed_owner_side_map_fails_without_falling_back() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write(OWNERS_PATH, OWNERS)?;
    fixture.commit("legacy map")?;
    let path = fixture.owners("malformed owner map")?;
    let error = assure::stop(&fixture.root, &catalog).unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains(&path.to_string_lossy().to_string()),
        "{error}"
    );
    assert!(error.contains(&catalog.sha256), "{error}");
    Ok(())
}

#[test]
fn origin_url_forms_and_case_resolve_the_same_owner_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let expected = fixture
        .scope
        .path()
        .join("assure/repos/p4suta__fixture.toml");
    for origin in [
        "https://github.com/P4suta/Fixture.git",
        "git@github.com:p4suta/fixture.git",
        "ssh://git@github.com/P4SUTA/FIXTURE.git/",
    ] {
        fixture.git(&["remote", "set-url", "origin", origin])?;
        assert_eq!(
            assure::owner_path(&fixture.root, &catalog)?,
            Some(expected.clone())
        );
    }
    for origin in [
        "https://github.com/../fixture",
        "https://example.com/p4suta/fixture.git",
    ] {
        fixture.git(&["remote", "set-url", "origin", origin])?;
        assert_eq!(assure::owner_path(&fixture.root, &catalog)?, None);
    }
    fixture.git(&["remote", "remove", "origin"])?;
    let local = assure::owner_path(&fixture.root, &catalog)?.context("missing local owner path")?;
    assert_eq!(
        local.parent(),
        Some(catalog.directory.join("repos/local").as_path())
    );
    assert_eq!(
        assure::owner_path(&fixture.root.join("."), &catalog)?,
        Some(local.clone())
    );
    let another = Fixture::new()?;
    another.git(&["remote", "remove", "origin"])?;
    assert_ne!(assure::owner_path(&another.root, &catalog)?, Some(local));
    fixture.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/P4suta/Fixture.git",
    ])?;
    assert_eq!(assure::owner_path(&fixture.root, &catalog)?, Some(expected));
    Ok(())
}

#[test]
fn catalog_identity_uses_its_version_and_exact_file_bytes() -> Result<()> {
    let fixture = Fixture::new()?;
    let path = fixture.scope.path().join("shapes.toml");
    let text = "version = 7\nexclude = []\nshape = []\n";
    fs::write(&path, text)?;
    let first = assure::catalog(&path)?;
    assert_eq!(first.version, 7);
    assert_eq!(
        first.sha256,
        "99ea4765a401a01658ebe6cb1f87e215db783b433b3a2a6930636b5e617318a4"
    );
    fs::write(&path, format!("{text}# different bytes\n"))?;
    let second = assure::catalog(&path)?;
    assert_eq!(second.version, first.version);
    assert_ne!(second.sha256, first.sha256);
    let outcome = assure::stop(&fixture.root, &first)?;
    assert_eq!(outcome.inputs.catalog_version, first.version);
    assert_eq!(outcome.inputs.catalog_sha256, first.sha256);
    fs::write(&path, "exclude = []\nshape = []\n")?;
    assert_eq!(assure::catalog(&path)?.version, 1);
    fs::write(&path, "version = 0\nexclude = []\nshape = []\n")?;
    assert!(assure::catalog(&path).is_err());
    Ok(())
}

#[test]
fn a_missing_base_or_head_refusal_still_names_the_catalog_and_base() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    let missing = "f".repeat(40);
    for (base, head, rule) in [
        (missing.as_str(), head.as_str(), "assure.base"),
        (head.as_str(), missing.as_str(), "assure.head"),
        ("main", head.as_str(), "assure.base"),
    ] {
        let refusal = assure::ready(&fixture.root, &catalog, base, head)
            .unwrap_err()
            .downcast::<Refusal>()
            .unwrap();
        assert_eq!(refusal.rule, rule);
        let evidence = refusal.evidence.join("\n");
        assert!(evidence.contains(&catalog.sha256), "{evidence}");
        assert!(evidence.contains(&format!("base={base}")), "{evidence}");
    }
    Ok(())
}

#[test]
fn a_new_branch_uses_the_advertised_upstream_default_instead_of_tracking_refs() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let base = fixture.git(&["rev-parse", "HEAD"])?;
    let upstream = fixture.scope.path().join("upstream.git");
    let upstream = upstream.to_str().unwrap();
    fixture.git(&["clone", "--bare", "--quiet", ".", upstream])?;
    fixture.git(&["remote", "set-url", "origin", upstream])?;
    fixture.write("src/lib.rs", PARSER)?;
    let head = fixture.commit("unowned shape")?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &head])?;
    fixture.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ])?;
    let line = format!(
        "refs/heads/topic {head} refs/heads/topic {}\n",
        "0".repeat(40)
    );
    let refusal = assure::push(&fixture.root, &catalog, "origin", line.as_bytes())
        .unwrap_err()
        .downcast::<Refusal>()
        .unwrap();
    assert_eq!(refusal.rule, "assure.added");
    assert!(
        refusal
            .evidence
            .iter()
            .any(|input| input.contains(&format!("base={base}")))
    );
    Ok(())
}

#[test]
fn an_empty_remote_admits_a_complete_initial_tree_without_gaps() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let upstream = fixture.scope.path().join("upstream.git");
    let upstream = upstream.to_str().unwrap();
    fixture.git(&["init", "--bare", "--quiet", upstream])?;
    fixture.git(&["remote", "set-url", "origin", upstream])?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    let line = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );

    assure::push(&fixture.root, &catalog, "origin", line.as_bytes())
}

#[test]
fn an_empty_remote_refuses_a_gap_from_before_the_latest_commit() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let upstream = fixture.scope.path().join("upstream.git");
    let upstream = upstream.to_str().unwrap();
    fixture.git(&["init", "--bare", "--quiet", upstream])?;
    fixture.git(&["remote", "set-url", "origin", upstream])?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.commit("unowned shape")?;
    fixture.write("README.md", "later metadata\n")?;
    let head = fixture.commit("later commit")?;
    let line = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );

    let refusal = assure::push(&fixture.root, &catalog, "origin", line.as_bytes())
        .unwrap_err()
        .downcast::<Refusal>()
        .unwrap();
    assert_eq!(refusal.rule, "assure.added");
    assert!(
        refusal
            .evidence
            .iter()
            .any(|input| input.contains("base=empty tree")),
        "{refusal:?}"
    );
    fixture.write(OWNERS_PATH, OWNERS)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "7")?;
    let owned = fixture.commit("own the initial parser")?;
    let owned_line = format!(
        "refs/heads/main {owned} refs/heads/main {}\n",
        "0".repeat(40)
    );
    assure::push(&fixture.root, &catalog, "origin", owned_line.as_bytes())?;
    Ok(())
}

#[test]
fn a_nonempty_remote_without_a_default_commit_is_never_an_empty_baseline() -> Result<()> {
    for tag_only in [false, true] {
        let fixture = Fixture::new()?;
        let catalog = fixture.catalog()?;
        let upstream = fixture.scope.path().join("upstream.git");
        let upstream = upstream.to_str().unwrap();
        let head = fixture.git(&["rev-parse", "HEAD"])?;
        if tag_only {
            fixture.git(&["init", "--bare", "--quiet", upstream])?;
            fixture.git(&[
                "--git-dir",
                upstream,
                "fetch",
                "--quiet",
                fixture.root.to_str().unwrap(),
                "HEAD:refs/tags/kept",
            ])?;
        } else {
            fixture.git(&["clone", "--bare", "--quiet", ".", upstream])?;
        }
        fixture.git(&["remote", "set-url", "origin", upstream])?;
        fixture.git(&[
            "--git-dir",
            upstream,
            "symbolic-ref",
            "HEAD",
            "refs/heads/unborn",
        ])?;
        assert_eq!(fixture.git(&["ls-remote", "origin", "HEAD"])?, "");
        assert_ne!(fixture.git(&["ls-remote", "origin"])?, "");
        let line = format!(
            "refs/heads/topic {head} refs/heads/topic {}\n",
            "0".repeat(40)
        );

        assert_eq!(
            rule(assure::push(
                &fixture.root,
                &catalog,
                "origin",
                line.as_bytes()
            ))
            .as_deref(),
            Some("assure.base"),
            "tag_only={tag_only}"
        );
    }
    Ok(())
}

#[test]
fn an_unavailable_remote_cannot_supply_an_empty_baseline() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let upstream = fixture.scope.path().join("missing.git");
    fixture.git(&["remote", "set-url", "origin", upstream.to_str().unwrap()])?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    let line = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );

    let error = assure::push(&fixture.root, &catalog, "origin", line.as_bytes()).unwrap_err();
    assert!(
        error.to_string().contains("ls-remote origin HEAD failed"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn old_gaps_do_not_block_unrelated_prs_but_a_touched_file_must_close_them_at_stop() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    fixture.write("src/a.rs", PARSER)?;
    fixture.write("src/b.rs", PARSER)?;
    let old = fixture.commit("older gaps")?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &old])?;

    fixture.write("README.md", "changed\n")?;
    fixture.stage()?;
    assert_eq!(rule(assure::commit(root, &catalog)), None);
    assert_eq!(assure::stop(root, &catalog)?.verdict, Verdict::Admit);
    let unrelated = fixture.commit("unrelated")?;
    let line = format!("refs/heads/main {unrelated} refs/heads/main {old}\n");
    assert_eq!(
        rule(assure::push(root, &catalog, "origin", line.as_bytes())),
        None
    );
    assert_eq!(rule(assure::ready(root, &catalog, &old, &unrelated)), None);

    fixture.write("src/a.rs", &format!("// unchanged parser\n{PARSER}"))?;
    let adjacent = fixture.commit("document the existing parser")?;
    assert_eq!(rule(assure::ready(root, &catalog, &old, &adjacent)), None);

    fixture.write("src/a.rs", &format!("{PARSER}// a touch\n"))?;
    let touched = assure::stop(root, &catalog)?;
    assert_eq!(touched.verdict, Verdict::Touched);
    assert_eq!(touched.gaps.len(), 1);

    fixture.write(
        "src/a.rs",
        &format!("// Exempt as disproportionate: a fixture parser of one digit\n{PARSER}"),
    )?;
    assert_eq!(assure::stop(root, &catalog)?.verdict, Verdict::Admit);
    let closing = fixture.commit("exempt one parser")?;
    assert_eq!(rule(assure::ready(root, &catalog, &old, &closing)), None);

    fixture.write(
        "src/b.rs",
        &format!("// Exempt as later: someday\n{PARSER}"),
    )?;
    let malformed = assure::stop(root, &catalog)?;
    assert_eq!(malformed.verdict, Verdict::Touched);
    assert_eq!(
        malformed.gaps.first().map(|gap| gap.kind.clone()),
        Some(Kind::Shape(Cause::MalformedExemption))
    );
    Ok(())
}

#[test]
fn renamed_files_retain_existing_gaps_at_commit_push_and_ready() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/original file.rs", &format!("{PARSER}\n{MAGIC}"))?;
    let base = fixture.commit("older gaps")?;
    fixture.git(&["config", "diff.renames", "false"])?;
    fs::create_dir(fixture.root.join("tools"))?;
    fixture.git(&["mv", "src/original file.rs", "tools/renamed file's.rs"])?;
    let outcome = assure::decide(
        &fixture.root,
        &catalog,
        dotfiles::shape_rules::Point::Commit,
        &assure::Tree::Commit(Some(base.clone())),
        &assure::Tree::Index,
    )?;
    assert!(outcome.change.before > 0);
    assert_eq!(outcome.change.added, 0);
    assert_eq!(outcome.change.closed, 0);
    assert_eq!(outcome.verdict, Verdict::Admit);
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    let head = fixture.commit("move the existing code")?;
    let pushed = format!("refs/heads/main {head} refs/heads/main {base}\n");
    assert_eq!(
        rule(assure::push(
            &fixture.root,
            &catalog,
            "origin",
            pushed.as_bytes()
        )),
        None
    );
    assert_eq!(
        rule(assure::ready(&fixture.root, &catalog, &base, &head)),
        None
    );
    Ok(())
}

#[test]
fn renamed_files_do_not_hide_new_sites_or_duplicate_occurrences() -> Result<()> {
    for added in ["pub fn another() -> u32 { 17 }\n", MAGIC] {
        let fixture = Fixture::new()?;
        let catalog = fixture.catalog()?;
        let original = format!("{PARSER}\n{MAGIC}");
        fixture.write("src/original.rs", &original)?;
        let base = fixture.commit("older gaps")?;
        fs::create_dir(fixture.root.join("tools"))?;
        fixture.git(&["mv", "src/original.rs", "tools/renamed.rs"])?;
        fixture.write("tools/renamed.rs", &format!("{original}\n{added}"))?;
        fixture.stage()?;
        let outcome = assure::decide(
            &fixture.root,
            &catalog,
            dotfiles::shape_rules::Point::Commit,
            &assure::Tree::Commit(Some(base.clone())),
            &assure::Tree::Index,
        )?;
        assert_eq!(outcome.verdict, Verdict::Added);
        assert_eq!(outcome.change.added, 1);
        assert_eq!(outcome.gaps.len(), 1);
        assert!(outcome.gaps.iter().all(|gap| gap.path == "tools/renamed.rs"
            && gap.shape == "magic-number"
            && gap.line > original.lines().count()));
        assert_eq!(
            rule(assure::commit(&fixture.root, &catalog)).as_deref(),
            Some("assure.added")
        );
        let head = fixture.commit("move and add a violation")?;
        assert_eq!(
            rule(assure::ready(&fixture.root, &catalog, &base, &head)).as_deref(),
            Some("assure.added")
        );
    }
    Ok(())
}

#[test]
fn copied_files_do_not_inherit_existing_gaps() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let original = format!("{PARSER}\n{MAGIC}");
    fixture.write("src/original.rs", &original)?;
    let base = fixture.commit("older gaps")?;
    fixture.write("tools/copied.rs", &original)?;
    fixture.stage()?;
    assert_eq!(
        rule(assure::commit(&fixture.root, &catalog)).as_deref(),
        Some("assure.added")
    );
    let head = fixture.commit("copy the existing code")?;
    assert_eq!(
        rule(assure::ready(&fixture.root, &catalog, &base, &head)).as_deref(),
        Some("assure.added")
    );
    Ok(())
}

#[test]
fn renamed_files_use_the_destination_ownership() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.write("fuzz/fuzz_targets/parse.rs", TARGET)?;
    fixture.write("fuzz/corpus/parse/seed", "1")?;
    fixture.owners(OWNERS)?;
    let base = fixture.commit("owned parser")?;
    assert_eq!(
        assure::survey(
            &fixture.root,
            &catalog,
            &assure::Tree::Commit(Some(base.clone())),
            None
        )?
        .gaps,
        Vec::<assure::Gap>::new()
    );
    fs::create_dir(fixture.root.join("tools"))?;
    fixture.git(&["mv", "src/lib.rs", "tools/parser.rs"])?;
    let outcome = assure::decide(
        &fixture.root,
        &catalog,
        dotfiles::shape_rules::Point::Commit,
        &assure::Tree::Commit(Some(base)),
        &assure::Tree::Index,
    )?;
    assert_eq!(outcome.verdict, Verdict::Added);
    assert!(
        outcome
            .gaps
            .iter()
            .any(|gap| gap.path == "tools/parser.rs" && gap.kind == Kind::Shape(Cause::Unowned))
    );
    Ok(())
}

#[test]
fn inherited_renamed_files_read_the_previous_parent_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.git(&["switch", "--quiet", "-c", "topic"])?;
    fixture.write("topic.md", "Topic work.\n")?;
    fixture.commit("topic documentation")?;
    fixture.git(&["switch", "--quiet", "main"])?;
    fixture.write("src/original.rs", &format!("{PARSER}\n{MAGIC}"))?;
    let incoming = fixture.commit("existing gaps on main")?;
    fixture.git(&["switch", "--quiet", "topic"])?;
    fixture.git(&["merge", "--no-commit", "--no-ff", "main"])?;
    fs::create_dir(fixture.root.join("tools"))?;
    fixture.git(&["mv", "src/original.rs", "tools/renamed.rs"])?;
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    fixture.write("tools/renamed.rs", &format!("{PARSER}\n{MAGIC}\n{MAGIC}"))?;
    fixture.stage()?;
    let outcome = assure::decide(
        &fixture.root,
        &catalog,
        dotfiles::shape_rules::Point::Commit,
        &assure::Tree::Commit(assure::resolve(&fixture.root, "HEAD")?),
        &assure::Tree::Index,
    )?;
    assert!(outcome.inputs.inherited.contains(&incoming));
    assert_eq!(outcome.verdict, Verdict::Added);
    assert_eq!(outcome.change.added, 1);
    Ok(())
}

/// One violation of each catalog rule that applies outside a decision core, in each language the catalog checks.
const ANTI_PATTERNS: [(&str, &str, &str); 7] = [
    (
        "src/retries.rs",
        "pub fn retries() -> u32 {\n    3\n}\n",
        "magic-number",
    ),
    (
        "src/shell.rs",
        "pub fn shell() -> &'static str {\n    \"/bin/zsh\"\n}\n",
        "hard-coded-location",
    ),
    (
        "src/clean.rs",
        "pub fn clean(path: &std::path::Path) {\n    let _ = std::fs::remove_file(path);\n}\n",
        "swallowed-error",
    ),
    (
        "src/quiet.rs",
        "#![allow(dead_code)]\nfn unused() {}\n",
        "lint-allow",
    ),
    (
        "scripts/clean.sh",
        "#!/bin/sh\nrm -f stale.lock || :\n",
        "shell-swallowed-error",
    ),
    (
        "web/wait.ts",
        "export function wait(): number {\n  return 30000;\n}\n",
        "typescript-magic-number",
    ),
    (
        "web/run.ts",
        "export function run(task: () => void): void {\n  try {\n    task();\n  } catch {}\n}\n",
        "empty-catch",
    ),
];

/// Each file of [`ANTI_PATTERNS`] after its fix.
const FIXED: [(&str, &str); 7] = [
    (
        "src/retries.rs",
        "const RETRIES: u32 = 3;\npub fn retries() -> u32 {\n    RETRIES\n}\n",
    ),
    (
        "src/shell.rs",
        "const SHELL: &str = \"/bin/zsh\";\npub fn shell() -> &'static str {\n    SHELL\n}\n",
    ),
    (
        "src/clean.rs",
        "pub fn clean(path: &std::path::Path) -> std::io::Result<()> {\n    std::fs::remove_file(path)\n}\n",
    ),
    ("src/quiet.rs", "pub fn used() {}\n"),
    ("scripts/clean.sh", "#!/bin/sh\nrm -f stale.lock\n"),
    (
        "web/wait.ts",
        "const DELAY_MS = 30000;\nexport function wait(): number {\n  return DELAY_MS;\n}\n",
    ),
    (
        "web/run.ts",
        "export function run(task: () => void): void {\n  task();\n}\n",
    ),
];

#[test]
fn each_anti_pattern_is_refused_at_every_point_with_its_rule_and_next_action_until_fixed()
-> Result<()> {
    if incident_fixture::run(
        "each_anti_pattern_is_refused_at_every_point_with_its_rule_and_next_action_until_fixed",
    )? {
        return Ok(());
    }
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    let base = fixture.git(&["rev-parse", "HEAD"])?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &base])?;
    for (path, text, _) in ANTI_PATTERNS {
        fixture.write(path, text)?;
    }
    let report = assure::start(root, &catalog)?.unwrap_or_default();
    let stopped = assure::stop(root, &catalog)?;
    assert_eq!(stopped.verdict, Verdict::Added);
    fixture.stage()?;
    let refused = assure::commit(root, &catalog).unwrap_err();
    let refused = refused.downcast_ref::<Refusal>().expect("a refusal");
    assert_eq!(refused.rule, "assure.added");
    refused.emit();
    for (path, _, rule) in ANTI_PATTERNS {
        let line = format!("{path}:");
        assert!(
            report.contains(&line) && report.contains(rule),
            "{rule}: {report}"
        );
        let evidence = refused
            .evidence
            .iter()
            .find(|evidence| evidence.starts_with(&line))
            .unwrap_or_else(|| panic!("no evidence for {path}: {refused:?}"));
        assert!(
            evidence.contains(rule) && evidence.contains("next: "),
            "{evidence}"
        );
    }
    let violating = fixture.commit("violations without the machine hooks")?;
    let push = format!("refs/heads/main {violating} refs/heads/main {base}\n");
    assert_eq!(
        emitted_rule(assure::push(root, &catalog, "origin", push.as_bytes())).as_deref(),
        Some("assure.added")
    );
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &base, &violating)).as_deref(),
        Some("assure.added")
    );

    for (path, text) in FIXED {
        fixture.write(path, text)?;
    }
    assert_eq!(assure::stop(root, &catalog)?.verdict, Verdict::Admit);
    fixture.stage()?;
    assert_eq!(emitted_rule(assure::commit(root, &catalog)), None);
    assert_eq!(assure::start(root, &catalog)?, None);
    let fixed = fixture.commit("fix every violation")?;
    let push = format!("refs/heads/main {fixed} refs/heads/main {violating}\n");
    assert_eq!(
        emitted_rule(assure::push(root, &catalog, "origin", push.as_bytes())),
        None
    );
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &base, &fixed)),
        None
    );
    incident_fixture::preserve(fixture.scope);
    Ok(())
}

#[test]
fn a_pr_that_weakens_a_budget_is_refused() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    fixture.write(
        OWNERS_PATH,
        "[[budget]]\nname = \"mutants-missed\"\nceiling = 0\n",
    )?;
    let base = fixture.commit("budget")?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &base])?;
    fixture.write(
        OWNERS_PATH,
        "[[budget]]\nname = \"mutants-missed\"\nceiling = 1\n",
    )?;
    let raised = fixture.commit("raise the ceiling")?;
    assert_eq!(
        rule(assure::ready(root, &catalog, &base, &raised)).as_deref(),
        Some("assure.lowered")
    );
    fixture.write(OWNERS_PATH, "")?;
    let removed = fixture.commit("drop the budget")?;
    assert_eq!(
        rule(assure::ready(root, &catalog, &base, &removed)).as_deref(),
        Some("assure.lowered")
    );
    fixture.write(
        OWNERS_PATH,
        "[[budget]]\nname = \"mutants-missed\"\nceiling = 0\n",
    )?;
    let kept = fixture.commit("keep the budget")?;
    assert_eq!(rule(assure::ready(root, &catalog, &base, &kept)), None);
    Ok(())
}

#[test]
fn a_decision_module_is_owned_by_its_own_harness_and_tests_are_never_read() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    fixture.write("src/gate_rules.rs", "pub fn admit() -> bool { true }\n")?;
    fixture.write("tests/parse.rs", PARSER)?;
    fixture.stage()?;
    let refused = assure::stop(root, &catalog)?;
    assert_eq!(refused.verdict, Verdict::Added);
    assert_eq!(refused.gaps.len(), 1);
    assert_eq!(
        refused.gaps.first().map(|gap| gap.shape.as_str()),
        Some("decision")
    );
    fixture.write(
        "src/gate_rules.rs",
        "pub fn admit() -> bool { true }\n#[cfg(kani)]\n#[kani::proof]\nfn admits() { assert!(admit()); }\n",
    )?;
    fixture.stage()?;
    assert_eq!(rule(assure::commit(root, &catalog)), None);
    Ok(())
}

const MAGIC: &str = "pub fn retries() -> u32 {\n    3\n}\n";

#[test]
fn merging_existing_gaps_admits_inheritance_but_refuses_new_merge_edits() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.git(&["switch", "--quiet", "-c", "topic"])?;
    fixture.write("docs/topic.md", "Topic documentation.\n")?;
    fixture.commit("topic documentation")?;
    fixture.git(&["switch", "--quiet", "main"])?;
    fixture.write("src/lib.rs", PARSER)?;
    let incoming = fixture.commit("legacy parser")?;
    let upstream = fixture.scope.path().join("upstream.git");
    let upstream = upstream.to_str().unwrap();
    fixture.git(&["clone", "--bare", "--quiet", ".", upstream])?;
    fixture.git(&["remote", "set-url", "origin", upstream])?;
    fixture.git(&["switch", "--quiet", "topic"])?;
    let old = fixture.git(&["rev-parse", "HEAD"])?;
    fixture.git(&["merge", "--no-commit", "--no-ff", "main"])?;

    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    assert_eq!(
        assure::stop(&fixture.root, &catalog)?.verdict,
        Verdict::Admit
    );

    fixture.write("src/new.rs", MAGIC)?;
    fixture.stage()?;
    assert_eq!(
        rule(assure::commit(&fixture.root, &catalog)).as_deref(),
        Some("assure.added")
    );
    fs::remove_file(fixture.root.join("src/new.rs"))?;
    fixture.stage()?;
    let merged = fixture.commit("merge main")?;
    let push = |head: &str| format!("refs/heads/topic {head} refs/heads/topic {old}\n");
    assert_eq!(
        rule(assure::push(
            &fixture.root,
            &catalog,
            "origin",
            push(&merged).as_bytes()
        )),
        None
    );
    assert_eq!(
        rule(assure::ready(&fixture.root, &catalog, &incoming, &merged)),
        None
    );

    fixture.write("src/new.rs", MAGIC)?;
    let added = fixture.commit("new violation after merging")?;
    assert_eq!(
        rule(assure::push(
            &fixture.root,
            &catalog,
            "origin",
            push(&added).as_bytes()
        ))
        .as_deref(),
        Some("assure.added")
    );
    Ok(())
}

#[test]
fn a_conflicted_worktree_merge_checks_the_resolution_against_both_parents() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let branch = fixture.scope.path().join("linked worktree with 'quotes'");
    fixture.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "topic",
        branch.to_str().unwrap(),
    ])?;
    fixture.write("README.md", "Main documentation.\n")?;
    fixture.write("src/lib.rs", PARSER)?;
    let incoming = fixture.commit("existing parser on main")?;
    fixture.root = branch;
    assert!(fixture.root.join(".git").is_file());
    fixture.write("README.md", "Topic documentation.\n")?;
    fixture.commit("topic documentation")?;
    let conflict = fixture_git::command("git", &fixture.config)
        .current_dir(&fixture.root)
        .args(["merge", "--no-commit", "--no-ff", "main"])
        .output()?;
    assert_eq!(conflict.status.code(), Some(1));
    assert_ne!(fixture.git(&["ls-files", "--unmerged"])?, "");
    fixture.write("README.md", "Main and topic documentation.\n")?;
    fixture.stage()?;
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    let inherited = assure::stop(&fixture.root, &catalog)?;
    assert_eq!(inherited.verdict, Verdict::Admit);
    assert!(inherited.inputs.inherited.contains(&incoming));

    fixture.write("src/lib.rs", &format!("{PARSER}\n{MAGIC}"))?;
    fixture.stage()?;
    assert_eq!(
        rule(assure::commit(&fixture.root, &catalog)).as_deref(),
        Some("assure.added")
    );
    fixture.write(
        "src/lib.rs",
        &format!("// edited during resolution\n{PARSER}"),
    )?;
    fixture.stage()?;
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    assert_eq!(
        assure::stop(&fixture.root, &catalog)?.verdict,
        Verdict::Touched
    );
    Ok(())
}

#[test]
fn merge_metadata_fails_closed_and_unpublished_parents_do_not_waive_push_gaps() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    let base = fixture.git(&["rev-parse", "HEAD"])?;
    let upstream = fixture.scope.path().join("upstream.git");
    fixture.git(&[
        "clone",
        "--bare",
        "--quiet",
        ".",
        upstream.to_str().unwrap(),
    ])?;
    fixture.git(&["remote", "set-url", "origin", upstream.to_str().unwrap()])?;
    let merge_path = fixture
        .root
        .join(fixture.git(&["rev-parse", "--git-path", "MERGE_HEAD"])?);
    for invalid in [
        String::new(),
        "main\n".to_owned(),
        format!("{}\n", "f".repeat(40)),
    ] {
        fs::write(&merge_path, invalid)?;
        let error = assure::commit(&fixture.root, &catalog).unwrap_err();
        assert!(format!("{error:#}").contains("MERGE_HEAD"));
    }
    fs::remove_file(&merge_path)?;
    fixture.git(&["switch", "--quiet", "-c", "unpublished"])?;
    fixture.write("src/lib.rs", PARSER)?;
    fixture.commit("unpublished parser")?;
    fixture.git(&["switch", "--quiet", "main"])?;
    fixture.write("README.md", "Main documentation.\n")?;
    fixture.commit("main documentation")?;
    fixture.git(&["merge", "--no-commit", "--no-ff", "unpublished"])?;
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    let merged = fixture.commit("merge unpublished work")?;
    let push = format!("refs/heads/main {merged} refs/heads/main {base}\n");
    assert_eq!(
        rule(assure::push(
            &fixture.root,
            &catalog,
            "origin",
            push.as_bytes()
        ))
        .as_deref(),
        Some("assure.added")
    );
    Ok(())
}

#[test]
fn a_pure_revert_passes_each_point_and_a_revert_that_adds_a_gap_does_not() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let root = &fixture.root;
    fixture.write("src/retries.rs", MAGIC)?;
    fixture.commit("an older magic number")?;
    fixture.write(
        "src/retries.rs",
        "const RETRIES: u32 = 3;\npub fn retries() -> u32 {\n    RETRIES\n}\n",
    )?;
    let named = fixture.commit("name the retries")?;
    fixture.git(&["update-ref", "refs/remotes/origin/main", &named])?;
    let push = |to: &str| format!("refs/heads/main {to} refs/heads/main {named}\n");

    fixture.git(&["revert", "--no-commit", &named])?;
    assert_eq!(emitted_rule(assure::commit(root, &catalog)), None);
    fixture.git(&["commit", "--quiet", "--no-edit"])?;
    let reverted = fixture.git(&["rev-parse", "HEAD"])?;
    assert_eq!(
        emitted_rule(assure::push(
            root,
            &catalog,
            "origin",
            push(&reverted).as_bytes()
        )),
        None
    );
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &named, &reverted)),
        None
    );

    fixture.git(&["reset", "--quiet", "--hard", &named])?;
    fixture.git(&["revert", "--no-commit", &named])?;
    fixture.write(
        "src/wait.rs",
        "pub fn wait(seconds: u64) -> u64 {\n    seconds * 1000\n}\n",
    )?;
    fixture.stage()?;
    assert_eq!(
        emitted_rule(assure::commit(root, &catalog)).as_deref(),
        Some("assure.added")
    );
    fixture.git(&["commit", "--quiet", "--no-edit"])?;
    let mixed = fixture.git(&["rev-parse", "HEAD"])?;
    assert_eq!(
        emitted_rule(assure::push(
            root,
            &catalog,
            "origin",
            push(&mixed).as_bytes()
        ))
        .as_deref(),
        Some("assure.added")
    );
    assert_eq!(
        emitted_rule(assure::ready(root, &catalog, &named, &mixed)).as_deref(),
        Some("assure.added")
    );
    Ok(())
}

#[test]
fn a_staged_revert_detects_renames_without_changing_refs() -> Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.catalog()?;
    fixture.write("src/retries.rs", MAGIC)?;
    fixture.commit("older magic number")?;
    fixture.write(
        "src/retries.rs",
        "const RETRIES: u32 = 3;\npub fn retries() -> u32 { RETRIES }\n",
    )?;
    let named = fixture.commit("name the retries")?;
    fixture.git(&["mv", "src/retries.rs", "src/renamed.rs"])?;
    let head = fixture.commit("rename the module")?;
    let refs = fixture.git(&["for-each-ref", "--format=%(refname) %(objectname)"])?;
    fixture.git(&["revert", "--no-commit", &named])?;
    assert_eq!(fixture.git(&["show", ":src/renamed.rs"])?, MAGIC.trim());
    assert_eq!(rule(assure::commit(&fixture.root, &catalog)), None);
    assert_eq!(fixture.git(&["rev-parse", "HEAD"])?, head);
    assert_eq!(
        fixture.git(&["for-each-ref", "--format=%(refname) %(objectname)"])?,
        refs
    );
    Ok(())
}

#[test]
fn numbers_in_code_that_verifies_demonstrates_or_derives_are_admitted() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    for path in [
        "fuzz/fuzz_targets/retries.rs",
        "examples/retries.rs",
        "src/generated.rs",
        "src/parser/tests.rs",
        "src/parser/kani_laws.rs",
        "src/retries.rs",
    ] {
        fixture.write(path, MAGIC)?;
    }
    let refused = assure::stop(&fixture.root, &catalog)?;
    let paths: Vec<_> = refused.gaps.iter().map(|gap| gap.path.as_str()).collect();
    assert_eq!(paths, ["src/retries.rs"]);
    Ok(())
}

#[test]
fn typescript_catalog_distinguishes_declarations_test_data_and_source() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let declaration = "export type Status = 30000;\n";
    let source = "export function wait(): number { return 30000; }\n";
    for path in [
        "crates/aozora-wasm/types/aozora_types.d.ts",
        "web/types/client.d.mts",
        "web/types/client.d.cts",
    ] {
        fixture.write(path, declaration)?;
    }
    for path in [
        "web/__tests__/__stubs__/bridge.ts",
        "web/__stubs__/bridge.ts",
        "web/fixtures/bridge.ts",
        "web/__fixtures__/bridge.ts",
        "web/tests/bridge.ts",
        "web/bridge.test.ts",
        "web/bridge.spec.ts",
        "web/src/fixtures.ts",
        "web/src/testimonials/wait.ts",
        "web/src/wait.ts",
    ] {
        fixture.write(path, source)?;
    }
    let survey = assure::survey(&fixture.root, &catalog, &assure::Tree::WorkingTree, None)?;
    let mut gaps: Vec<_> = survey
        .gaps
        .iter()
        .map(|gap| (gap.shape.as_str(), gap.path.as_str()))
        .collect();
    gaps.sort_unstable();
    assert_eq!(
        gaps,
        [
            ("typescript-magic-number", "web/src/fixtures.ts"),
            ("typescript-magic-number", "web/src/testimonials/wait.ts"),
            ("typescript-magic-number", "web/src/wait.ts"),
        ]
    );
    Ok(())
}

#[test]
fn typescript_catalog_reads_generated_markers_from_the_surveyed_tree() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let source = "export function wait(): number { return 30000; }\n";
    let marked = "web/generated/client with 'quotes'.ts";
    fixture.write(marked, source)?;
    fixture.write("web/generated/authored.ts", source)?;
    fixture.write("web/generated/unspecified.ts", source)?;
    fixture.write("web/explicit.ts", source)?;
    fixture.write("web/negative.ts", source)?;
    fixture.write("web/unknown.ts", source)?;
    fixture.write("web/src/wait.ts", source)?;
    fixture.write("src/retries.rs", MAGIC)?;
    fixture.write(
        ".gitattributes",
        "web/generated/** linguist-generated\nweb/explicit.ts linguist-generated=true\nweb/negative.ts linguist-generated=false\nweb/unknown.ts linguist-generated=future-value\n*.rs linguist-generated\n",
    )?;
    fixture.write(
        "web/generated/.gitattributes",
        "authored.ts -linguist-generated\nunspecified.ts !linguist-generated\n",
    )?;
    let commit = fixture.commit("mark generated TypeScript")?;
    fixture.write(".git/info/attributes", "*.ts linguist-generated\n")?;
    fixture.write(".git/owner-attributes", "*.ts linguist-generated\n")?;
    fixture.git(&["config", "core.attributesFile", ".git/owner-attributes"])?;
    let paths = |tree: &assure::Tree, scope: Option<&std::collections::BTreeSet<String>>| {
        let survey = assure::survey(&fixture.root, &catalog, tree, scope)?;
        let mut paths: Vec<_> = survey.gaps.into_iter().map(|gap| gap.path).collect();
        paths.sort_unstable();
        Ok::<_, anyhow::Error>(paths)
    };
    let authored = [
        "src/retries.rs",
        "web/generated/authored.ts",
        "web/generated/unspecified.ts",
        "web/negative.ts",
        "web/src/wait.ts",
        "web/unknown.ts",
    ];
    assert_eq!(paths(&assure::Tree::WorkingTree, None)?, authored);
    assert_eq!(paths(&assure::Tree::Index, None)?, authored);
    assert_eq!(
        paths(&assure::Tree::Commit(Some(commit.clone())), None)?,
        authored
    );
    let scope = std::collections::BTreeSet::from([marked.to_owned()]);
    assert_eq!(
        paths(&assure::Tree::WorkingTree, Some(&scope))?,
        Vec::<String>::new()
    );
    fixture.write(".gitattributes", "*.ts -linguist-generated\n")?;
    assert_eq!(paths(&assure::Tree::WorkingTree, Some(&scope))?, [marked]);
    assert_eq!(
        paths(&assure::Tree::Index, Some(&scope))?,
        Vec::<String>::new()
    );
    fixture.stage()?;
    fixture.write(".gitattributes", "*.ts linguist-generated\n")?;
    assert_eq!(
        paths(&assure::Tree::WorkingTree, Some(&scope))?,
        Vec::<String>::new()
    );
    assert_eq!(paths(&assure::Tree::Index, Some(&scope))?, [marked]);
    assert_eq!(
        paths(&assure::Tree::Commit(Some(commit)), Some(&scope))?,
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn typescript_catalog_rechecks_source_when_only_generated_metadata_changes() -> Result<()> {
    for remove in [false, true] {
        let catalog = catalog()?;
        let fixture = Fixture::new()?;
        fixture.write(
            "web/client.ts",
            "export function wait(): number { return 30000; }\n",
        )?;
        fixture.write(".gitattributes", "*.ts linguist-generated\n")?;
        fixture.commit("mark generated source")?;
        if remove {
            std::fs::remove_file(fixture.root.join(".gitattributes"))?;
        } else {
            fixture.write(".gitattributes", "*.ts -linguist-generated\n")?;
        }
        fixture.stage()?;
        assert_eq!(
            rule(assure::commit(&fixture.root, &catalog)).as_deref(),
            Some("assure.added"),
            "attribute removal={remove} must recheck the now-authored source"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn typescript_catalog_matches_git_for_working_tree_attribute_symlinks() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let path = "web/client.ts";
    fixture.write(path, "export function wait(): number { return 30000; }\n")?;
    fixture.write("attribute-source", "*.ts linguist-generated\n")?;
    std::os::unix::fs::symlink("attribute-source", fixture.root.join(".gitattributes"))?;
    let native = fixture.git(&["check-attr", "linguist-generated", "--", path])?;
    let omitted = native == format!("{path}: linguist-generated: set");
    let survey = assure::survey(&fixture.root, &catalog, &assure::Tree::WorkingTree, None)?;
    assert_eq!(survey.gaps.len(), usize::from(!omitted), "{native}");
    Ok(())
}

#[test]
fn typescript_catalog_matches_git_for_index_and_commit_attribute_symlinks() -> Result<()> {
    let catalog = catalog()?;
    let fixture = Fixture::new()?;
    let path = "web/client.ts";
    fixture.write(path, "export function wait(): number { return 30000; }\n")?;
    fixture.write(".gitattributes", "*.ts linguist-generated\n")?;
    fixture.stage()?;
    let object = fixture.git(&["rev-parse", ":.gitattributes"])?;
    fixture.git(&[
        "update-index",
        "--cacheinfo",
        &format!("120000,{object},.gitattributes"),
    ])?;
    fixture.git(&["commit", "--quiet", "-m", "attribute symlink mode"])?;
    let commit = fixture.git(&["rev-parse", "HEAD"])?;
    let native = fixture.git(&["check-attr", "--cached", "linguist-generated", "--", path])?;
    let omitted = native == format!("{path}: linguist-generated: set");
    for tree in [assure::Tree::Index, assure::Tree::Commit(Some(commit))] {
        let survey = assure::survey(&fixture.root, &catalog, &tree, None)?;
        assert_eq!(
            survey.gaps.len(),
            usize::from(!omitted),
            "{tree:?}: {native}"
        );
    }
    Ok(())
}

#[test]
fn this_repository_has_no_gap() -> Result<()> {
    let catalog = catalog()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let survey = assure::survey(&root, &catalog, &assure::Tree::WorkingTree, None)?;
    let gaps: Vec<String> = survey
        .gaps
        .iter()
        .map(|gap| assure::describe(&catalog, gap))
        .collect();
    assert!(gaps.is_empty(), "{gaps:#?}");
    Ok(())
}
