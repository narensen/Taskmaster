# Offline Git project handoff

A small, user-initiated handoff tool built only from the Python standard library
and an installed `git` executable. It exports the current committed `HEAD` as a
`git bundle` inside a package directory, alongside a JSON manifest containing the
bundle's SHA-256 checksum. Verification and import are offline and validate the
manifest, checksum, bundle refs, and bundle integrity before creating anything.
An optional explicit `transfer` command sends an exported package to a nominated
SSH host alias and imports it there.

The package is a directory containing:

```text
manifest.json
project.bundle
```

Export, verify, and import contact no network; the user moves or copies the package
directory between machines or accounts. Only the explicit `transfer` command runs
SSH, and it never configures a Git remote or uploads anything on its own.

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

## SSH transfer

The `transfer` command is one explicit, user-initiated SSH operation. It first
verifies the local package, then connects to a nominated host alias from your SSH
configuration, uploads only `manifest.json` and the verified bundle to a new
private temporary package directory, verifies the bundle on the destination with
the existing remote `handoff.py`, imports it into a fresh destination using the
remote `handoff.py import`, and removes the temporary package directory.

```bash
python3 scripts/handoff/handoff.py transfer \
  --package /path/to/project-handoff \
  --host my-ssh-alias \
  --remote-script /path/to/project/scripts/handoff/handoff.py \
  --remote-dest /path/to/new-project
```

Preview the exact planned steps without connecting or uploading:

```bash
python3 scripts/handoff/handoff.py transfer \
  --package /path/to/project-handoff \
  --host my-ssh-alias \
  --remote-script /path/to/project/scripts/handoff/handoff.py \
  --remote-dest /path/to/new-project \
  --dry-run
```

`--host` must be a plain SSH host alias (letters, digits, `.`, `_`, `-`; no
`user@`, whitespace, shell syntax, URL, or leading `-`). OpenSSH is invoked with
`-T`, `BatchMode=yes`, `StrictHostKeyChecking=yes`, `ForwardAgent=no`,
`ClearAllForwardings=yes`, and a connection timeout. Unknown or changed host keys
are rejected; the host alias must already have a trusted entry in your
`known_hosts`, and authentication must work non-interactively through your
existing SSH configuration or agent. The tool never supplies passwords, reads or
uploads keys, forwards an agent, or stores credentials.

`--remote-script` and `--remote-dest` must be absolute paths; the remote host
needs Python 3 (or `--remote-python`), `git`, and the existing `handoff.py` at
`--remote-script`. Remote arguments are passed as separate quoted command
arguments through `shlex.join`; no input is interpolated into a local shell or
remote shell command without quoting. The upload uses exclusive file creation
inside a newly created temporary directory, and `handoff.py import` refuses any
existing non-empty destination, so nothing is overwritten. Only the manifest and
the bundle named by the manifest are uploaded; extra files in the local package
directory are not uploaded, and `handoff.py` itself is never uploaded implicitly.
The temporary remote package directory is removed after success and best-effort
cleanup is attempted after failure.

`transfer` never commits, pushes, deploys, configures an SSH host, or adds a Git
remote. It does not run as a daemon or in the background.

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
  configuration, and Git hooks. Git transport is restricted to local files for
  export, verify, and import.
- SSH transfer is only performed by the explicit `transfer` command (or previewed
  with `--dry-run`). It requires strict host key checking and non-interactive SSH
  authentication already configured by the user; the tool has no credential store
  and never uploads additional local files.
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
- Export, verify, and import assume a locally installed `git` and filesystem and
  perform no network operations. `transfer` requires a locally installed OpenSSH
  client, an existing trusted host alias, and a remote host with `git`, Python 3,
  and an existing `handoff.py`. Network access happens only when `transfer` is run
  without `--dry-run`.

## Exit codes

- `0`: success.
- `1`: verification, export, or import failure (refused dirty tree, corruption,
  existing non-empty destination, Git error).
- `2`: invalid command-line arguments.

## Tests

The tests are offline and use temporary directories, local Git repositories, a
fake SSH executable that runs remote commands locally, and no network:

```bash
python3 -m unittest discover -s scripts/handoff -p 'test_*.py'
# or
python3 scripts/handoff/test_handoff.py
```

## Devices transfer targets

On the computer running the daemon, create `~/.taskmaster/handoff-targets.json`
with a JSON array. Each entry allows one project to be sent to one SSH alias
and destination. Use absolute paths. The destination must be fresh.

```json
[
  {
    "name": "Oracle lab",
    "project": "/home/example/my-project",
    "host": "oracle-lab",
    "script": "/home/ubuntu/Taskmaster/scripts/handoff/handoff.py",
    "destination": "/home/ubuntu/projects/my-project"
  }
]
```

The source project must be the root of the Git repository. Configure the alias,
SSH identity and trusted host key on the daemon machine. Install the handoff
script, Python 3 and Git on the destination first. Keep credentials out of this
file. Restrict access to your user. Devices shows only matching targets. The
browser submits the target name and the daemon resolves all paths locally.

A confirmed transfer includes the entire reachable Git history. Check that
history for sensitive files before sharing it. Transfer leaves the original
checkout and running agents in place. To transfer another checkpoint later,
choose a fresh destination.
