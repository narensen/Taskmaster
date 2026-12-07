//! `tm-review`: review a range of commits in any git repository.
//!
//! ```text
//! tm-review <repo | url> [--base <rev>] [--head <rev>] [--pr <n>] [--dirty]
//!           [--reviewer <harness>] [--verifier <harness>]
//!           [--reviewer-model <m>] [--verifier-model <m>] [--install-lints] [--keep]
//!           [--sarif] [--sarif-out <path>] [--json] [--post-pr] [--repo <owner/repo>]
//!           [--fail-on-findings]
//! ```
//!
//! `url` is a GitHub, GitLab, Bitbucket, Gitea, Forgejo, Codeberg, Azure DevOps or SourceHut
//! repository or request. `--pr` reviews that request on the local `origin`. `--dirty`
//! reviews uncommitted changes.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use tm_harness::harness;
use tm_review::post;
use tm_review::run::{Options, run};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Markdown,
    Sarif,
    Json,
}

struct Args {
    options: Options,
    reviewer: String,
    verifier: String,
    format: OutputFormat,
    sarif_out: Option<PathBuf>,
    post_pr: bool,
    repo_slug: Option<String>,
    fail_on_findings: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> anyhow::Result<Args> {
    let mut args = iter.into_iter();
    let usage = "usage: tm-review <repo | url> [--base <rev>] [--head <rev>] [--pr <n>] [--dirty] \
                 [--reviewer <harness>] [--verifier <harness>] [--reviewer-model <m>] \
                 [--verifier-model <m>] [--install-lints] [--keep] \
                 [--sarif] [--sarif-out <path>] [--json] [--post-pr] [--repo <owner/repo>] \
                 [--fail-on-findings]\n\
                 url: GitHub, GitLab, Bitbucket, Gitea, Forgejo, Codeberg, Azure DevOps, SourceHut\n\
                 harnesses: claude, agy, grok, codex, opencode, openrouter, or custom ACP/native ids";
    let spec = args.next().context(usage)?;
    let mut o = Options::new(spec);
    // Different harnesses by default, so the verifier does not share the reviewer's blind spots.
    let mut reviewer = String::from("claude");
    let mut verifier = String::from("agy");
    let mut format = OutputFormat::Markdown;
    let mut sarif_out: Option<PathBuf> = None;
    let mut post_pr = false;
    let mut repo_slug: Option<String> = None;
    let mut fail_on_findings = false;

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--keep" => {
                o.keep = true;
                continue;
            }
            "--install-lints" => {
                o.install_lints = true;
                continue;
            }
            "--dirty" => {
                o.dirty = true;
                continue;
            }
            "--sarif" => {
                format = OutputFormat::Sarif;
                continue;
            }
            "--json" => {
                format = OutputFormat::Json;
                continue;
            }
            "--post-pr" => {
                post_pr = true;
                continue;
            }
            "--fail-on-findings" => {
                fail_on_findings = true;
                continue;
            }
            _ => {}
        }
        let value = args.next().with_context(|| format!("{flag} needs a value\n{usage}"))?;
        match flag.as_str() {
            "--base" => o.base = Some(value),
            "--head" => o.head = Some(value),
            "--pr" => {
                o.pr = Some(value.parse().with_context(|| format!("`--pr` needs a request number\n{usage}"))?);
            }
            "--reviewer" => reviewer = value,
            "--verifier" => verifier = value,
            "--reviewer-model" => o.reviewer_model = Some(value),
            "--verifier-model" => o.verifier_model = Some(value),
            "--sarif-out" => sarif_out = Some(PathBuf::from(value)),
            "--repo" => repo_slug = Some(value),
            other => bail!("unknown option `{other}`\n{usage}"),
        }
    }
    Ok(Args {
        options: o,
        reviewer,
        verifier,
        format,
        sarif_out,
        post_pr,
        repo_slug,
        fail_on_findings,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = parse_args(std::env::args().skip(1))?;
    let report = run(&args.options, harness(&args.reviewer)?, harness(&args.verifier)?).await?;

    if let Some(ref path) = args.sarif_out {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, report.render_sarif())
            .with_context(|| format!("cannot write SARIF to {}", path.display()))?;
    }

    match args.format {
        OutputFormat::Markdown => print!("{}", report.render()),
        OutputFormat::Sarif => print!("{}", report.render_sarif()),
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&report)?),
    }

    if args.post_pr {
        let pr_number = post::resolve_pr_number(&args.options.spec, args.options.pr)
            .context("`--post-pr` requires `--pr <number>`, a GitHub PR URL, or GITHUB_PR_NUMBER")?;
        let repo_slug = post::resolve_github_repo(&args.options.spec, args.repo_slug.as_deref())
            .context("`--post-pr` could not determine GitHub `owner/repo` (pass `--repo owner/repo` or set GITHUB_REPOSITORY)")?;
        let cwd = Path::new(&args.options.spec);
        let posted = post::post_pr_review(cwd.is_dir().then_some(cwd), &repo_slug, pr_number, &report)?;
        eprintln!("tm-review: {posted}");
    }

    if args.fail_on_findings && report.confirmed().next().is_some() {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sarif_post_pr_and_fail_on_findings_flags() {
        let parsed = parse_args(vec![
            ".".into(),
            "--pr".into(),
            "77".into(),
            "--sarif".into(),
            "--sarif-out".into(),
            "out/review.sarif".into(),
            "--post-pr".into(),
            "--repo".into(),
            "narensen/Taskmaster".into(),
            "--fail-on-findings".into(),
        ])
        .unwrap();
        assert_eq!(parsed.options.pr, Some(77));
        assert_eq!(parsed.format, OutputFormat::Sarif);
        assert_eq!(parsed.sarif_out, Some(PathBuf::from("out/review.sarif")));
        assert!(parsed.post_pr);
        assert_eq!(parsed.repo_slug.as_deref(), Some("narensen/Taskmaster"));
        assert!(parsed.fail_on_findings);
    }
}
