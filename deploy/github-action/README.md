# Taskmaster Headless Review GitHub Action

Runs `tm-review --sarif --post-pr` on pull requests, uploads verified findings to GitHub Code Scanning via SARIF 2.1.0, and responds to `@taskmaster fix` PR comments from repository maintainers/collaborators.

## Quick Setup

1. Copy [taskmaster-review.yml](taskmaster-review.yml) into your repository at `.github/workflows/taskmaster-review.yml`.
2. Add your model provider key (`OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`, or `OPENAI_API_KEY`) to repository Secrets.
3. Optional: add `.taskmaster/REVIEW.md` at the repo root (or nested `REVIEW.md` files) to enforce project-specific review rules.

## CLI Usage

```bash
# Generate SARIF 2.1.0 locally
tm-review . --base main --head HEAD --sarif > tm-review.sarif

# Review a PR, save SARIF, post inline comments, and fail CI on confirmed findings
tm-review . --pr 42 --sarif-out tm-review.sarif --post-pr --fail-on-findings
```
