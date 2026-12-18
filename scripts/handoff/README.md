# Offline Git project handoff

A small, user-initiated handoff tool built only from the Python standard library
and an installed `git` executable. It exports the current committed `HEAD` as a
`git bundle` inside a package directory, alongside a JSON manifest containing the
bundle's SHA-256 checksum. Verification and import are offline and validate the
manifest, checksum, bundle refs, and bundle integrity before creating anything.

The package is a directory containing:

```text
manifest.json
project.bundle
```

Nothing is sent anywhere; the user moves or copies the package directory between
machines or accounts. The tool never contacts a network or configures a remote.

## Export

```bash
python3 scripts/handoff/handoff.py export \
  --repo /path/to/project \
  --out /path/to/project-handoff
```

`--repo` defaults to the current directory. The repository must be a non-bare Git
working tree with a committed `HEAD`. `--out` must be absent or an empty
directory; export builds the package in a temporary sibling directory and moves
it into place only after the bundle has been verified and the manifest written.

By default export refuses a dirty working tree (staged changes, unstaged changes,
or untracked files). To explicitly export only the committed `HEAD` from a dirty
tree, pass:

```bash
python3 scripts/handoff/handoff.py export --repo . --out ./handoff --allow-dirty
```

Even with `--allow-dirty`, uncommitted and untracked files are never included;
the manifest records `"source_worktree_clean": false`. The exported content is
always exactly the committed `HEAD` tree and its reachable history.

## Verify

```bash
python3 scripts/handoff/handoff.py verify --package /path/to/project-handoff
```

Verification checks:

- `manifest.json` exists, is valid JSON, and matches schema version 1;
- `bundle.file` is a plain filename inside the package, not a symlink or path
  escape;
- the bundle's byte size and SHA-256 match the manifest;
- `git bundle list-heads` lists only the expected refs (the current branch ref
  when on a branch, plus `HEAD`; or only `HEAD` when detached), and every ref
  points to the manifest's commit;
- `git bundle verify` succeeds in a fresh empty repository, which rejects broken
  bundles and bundles with missing history prerequisites (for example a bundle
  produced from a shallow clone).

## Import

```bash
python3 scripts/handoff/handoff.py import \
  --package /path/to/project-handoff \
  --dest /path/to/new-project
```

Import verifies the package first, then creates a new Git repository in a
temporary sibling directory, fetches the verified bundle into it, checks out the
recorded branch (or detached `HEAD`), verifies the commit and that there are no
remotes, and moves the fresh repository into `--dest`. The destination must be
absent or an empty directory. Any existing non-empty destination is refused
before changes are made, and a failed verification or import never overwrites
existing work.

The imported repository has no remotes configured. Its working tree matches the
exported commit and contains no uncommitted or untracked files from the source.

## Manifest

Example `manifest.json`:

```json
{
  "schema_version": 1,
  "kind": "git-project-handoff",
  "created_at": "2026-12-18T12:34:56.789Z",
  "bundle": {
    "file": "project.bundle",
    "bytes": 12345,
    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
  },
  "head": {
    "commit": "0123456789abcdef0123456789abcdef01234567",
    "branch": "main",
    "detached": false
  },
  "contents": {
    "full_history_reachable_from_head": true,
    "includes_remotes": false,
    "includes_credentials": false,
    "includes_uncommitted_files": false,
    "source_worktree_clean": true
  }
}
```

For a detached export, `head.branch` is `null` and `head.detached` is `true`.
The manifest intentionally records no source path, remote URL, or credentials.

## Safety and exclusions

- Only the current committed `HEAD` and the history reachable from it are
  exported. Other local branches, tags, stashes, reflogs, and untracked or
  ignored files are not included.
- The bundle contains Git objects and refs only. It does not include `.git/config`,
  remote URLs, configured credentials, hooks, reflogs, or other `.git` metadata.
- No remotes or credentials are added to the manifest, and import creates a fresh
  repository with no remotes.
- The runner ignores inherited Git repository overrides, global and system Git
  configuration, and Git hooks. Git transport is restricted to local files.
- Dirty exports are refused by default. `--allow-dirty` is an explicit opt-in
  that still exports committed `HEAD` only.
- The SHA-256 in the manifest is an integrity checksum, not a cryptographic
  signature. It detects corruption or accidental modification of the package, but
  anyone who can rewrite both files can also replace the checksum. Use a trusted
  channel and verify the checksum out of band if origin authenticity matters.
- The package is not encrypted. Treat it as sensitive as the Git history it
  contains.

## History privacy and limitations

A handoff copies the full committed history reachable from `HEAD`, not just the
current snapshot. Every commit's author and committer names and email addresses,
timestamps, commit messages, parent history, and every file content ever committed
remain in the bundle, including files deleted in later commits. If credentials,
tokens, personal data, or confidential material were ever committed, they remain
recoverable from this history even if they are absent from the current working
tree. Rotate leaked secrets separately; removing them requires rewriting history
before export or creating a fresh orphan snapshot outside this tool. Do not share
a handoff of a repository whose history contains material you are not allowed to
share.

Other limitations:

- This is a handoff, not a backup or synchronization tool: there is no merge,
  incremental update, remote, or conflict handling.
- Submodule contents are not included (only the Gitlink commit IDs recorded in the
  repository's history). Clone or hand off submodules separately.
- Git LFS objects are not included unless they happen to be committed as regular
  Git objects; LFS repositories normally contain only pointer files. Fetch LFS
  objects separately from their store.
- Shallow or otherwise incomplete repositories are refused because a
  self-contained bundle with complete reachable history cannot be verified.
- Local-only Git metadata such as config, hooks, reflogs, stashes, extra branches
  and tags, and uncommitted/untracked/ignored working-tree files is not included.
- The tool assumes a local installed `git` and filesystem; it performs no network
  operations and requires no network access.

## Exit codes

- `0`: success.
- `1`: verification, export, or import failure (refused dirty tree, corruption,
  existing non-empty destination, Git error).
- `2`: invalid command-line arguments.

## Tests

The tests are offline and use temporary directories, local Git repositories, and
no network:

```bash
python3 -m unittest discover -s scripts/handoff -p 'test_*.py'
# or
python3 scripts/handoff/test_handoff.py
```
