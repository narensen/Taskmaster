#!/usr/bin/env python3
"""Offline, user-initiated Git project handoff built on git bundle.

Exports the current committed HEAD (and only its reachable history) into a
directory containing a git bundle plus a JSON manifest with a SHA-256 checksum.
Verification and import check the manifest, checksum, bundle refs, and bundle
integrity before creating any destination files. Export, verify, and import do
not use the network. The explicit ``transfer`` subcommand runs a user-initiated
SSH transfer to a nominated host alias using strict host key checking.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import hashlib
import json
import os
import re
import secrets
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

SCHEMA_VERSION = 1
KIND = "git-project-handoff"
MANIFEST_FILENAME = "manifest.json"
BUNDLE_FILENAME = "project.bundle"
HASH_CHUNK_SIZE = 1024 * 1024
GIT_TIMEOUT_SECONDS = 600
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
COMMIT_RE = re.compile(r"^(?:[0-9a-f]{40}|[0-9a-f]{64})$")
SSH_HOST_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,252}$")
SSH_TIMEOUT_SECONDS = 3600
SSH_OPTIONS = (
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ConnectTimeout=15",
)
_REMOTE_MKTEMP_CODE = (
    "import sys, tempfile\n"
    "print(tempfile.mkdtemp(prefix=sys.argv[1]))\n"
)
_REMOTE_UPLOAD_CODE = (
    "import os, shutil, sys\n"
    "fd = os.open(sys.argv[1], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)\n"
    "with os.fdopen(fd, 'wb') as dst:\n"
    "    shutil.copyfileobj(sys.stdin.buffer, dst)\n"
)
_REMOTE_CLEANUP_CODE = (
    "import pathlib, sys\n"
    "stage = pathlib.Path(sys.argv[1])\n"
    "if stage.is_symlink(): raise SystemExit('Invalid staging directory')\n"
    "for name in ('manifest.json', 'project.bundle'):\n"
    "    (stage / name).unlink(missing_ok=True)\n"
    "stage.rmdir()\n"
)


class HandoffError(Exception):
    """A user-facing handoff error."""


def utc_now() -> str:
    return (
        _dt.datetime.now(_dt.timezone.utc)
        .isoformat(timespec="milliseconds")
        .replace("+00:00", "Z")
    )


def absolute_path(raw: str) -> Path:
    return Path(os.path.abspath(os.path.expanduser(raw)))


def sha256_file(path: Path) -> tuple[int, str]:
    digest = hashlib.sha256()
    total = 0
    try:
        with path.open("rb") as handle:
            while True:
                chunk = handle.read(HASH_CHUNK_SIZE)
                if not chunk:
                    break
                total += len(chunk)
                digest.update(chunk)
    except OSError as exc:
        raise HandoffError(f"could not read {path}: {exc}") from exc
    return total, digest.hexdigest()


def _git_executable() -> str:
    exe = shutil.which("git")
    if not exe:
        raise HandoffError("git executable not found on PATH")
    return exe


def run_git(args: list[str], *, timeout: int = GIT_TIMEOUT_SECONDS) -> subprocess.CompletedProcess[str]:
    # A caller such as a Git hook may have selected a different repository.
    # Keep verification and checkout independent of that repository and its config.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(
        GIT_TERMINAL_PROMPT="0",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_ALLOW_PROTOCOL="file",
        GIT_NO_LAZY_FETCH="1",
    )
    try:
        return subprocess.run(
            [_git_executable(), "-c", f"core.hooksPath={os.devnull}", *args],
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        raise HandoffError(f"git command timed out after {timeout}s") from exc
    except OSError as exc:
        raise HandoffError(f"could not run git: {exc}") from exc


def require_git(
    args: list[str],
    context: str,
    *,
    timeout: int = GIT_TIMEOUT_SECONDS,
) -> subprocess.CompletedProcess[str]:
    proc = run_git(args, timeout=timeout)
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit status {proc.returncode}"
        raise HandoffError(f"{context}: {detail}")
    return proc


def is_valid_branch_name(branch: str) -> bool:
    if (
        not branch
        or branch.startswith("-")
        or branch.startswith("/")
        or branch.endswith("/")
        or branch.endswith(".")
        or "//" in branch
        or ".." in branch
        or "@{" in branch
    ):
        return False
    for char in branch:
        if char.isspace() or ord(char) < 32 or ord(char) == 127 or char in "~^:?*[\\":
            return False
    return True


def ensure_output_available(out: Path) -> None:
    if out.is_symlink():
        raise HandoffError(f"output path is a symbolic link: {out}")
    if out.exists():
        if not out.is_dir():
            raise HandoffError(f"output path exists and is not a directory: {out}")
        try:
            non_empty = any(out.iterdir())
        except OSError as exc:
            raise HandoffError(f"could not inspect output directory {out}: {exc}") from exc
        if non_empty:
            raise HandoffError(f"output directory already exists and is not empty: {out}")


def validate_destination(dest: Path) -> None:
    if dest.is_symlink():
        raise HandoffError(f"destination is a symbolic link: {dest}")
    if dest.exists():
        if not dest.is_dir():
            raise HandoffError(f"destination exists and is not a directory: {dest}")
        try:
            non_empty = any(dest.iterdir())
        except OSError as exc:
            raise HandoffError(f"could not inspect destination {dest}: {exc}") from exc
        if non_empty:
            raise HandoffError(
                f"destination already exists and is not empty; refusing to overwrite: {dest}"
            )


def inspect_bundle(bundle_path: Path, commit: str, branch: str | None) -> None:
    """Validate refs, commit target, and complete offline history of a bundle."""
    proc = require_git(["bundle", "list-heads", str(bundle_path)], "git bundle list-heads failed")
    refs: dict[str, str] = {}
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) != 2:
            raise HandoffError(f"unexpected git bundle list-heads output: {line!r}")
        sha, ref = parts
        if not COMMIT_RE.match(sha):
            raise HandoffError(f"bundle ref {ref} has an invalid commit id: {sha!r}")
        if ref in refs:
            raise HandoffError(f"bundle lists duplicate ref: {ref}")
        refs[ref] = sha

    if branch is None:
        expected_refs = {"HEAD"}
    else:
        expected_refs = {"HEAD", f"refs/heads/{branch}"}
    if set(refs) != expected_refs:
        found = ", ".join(sorted(refs)) or "none"
        expected = ", ".join(sorted(expected_refs))
        raise HandoffError(
            f"bundle refs do not match the exported HEAD (expected {expected}; found {found})"
        )
    for ref, sha in refs.items():
        if sha != commit:
            raise HandoffError(f"bundle ref {ref} points to {sha}, expected {commit}")

    # Verify in an empty repository so any missing prerequisite (for example from
    # a shallow clone) is detected and only self-contained history is accepted.
    with tempfile.TemporaryDirectory(prefix="handoff-verify-") as td:
        require_git(["init", "-q", td], "could not create temporary repository for bundle verification")
        require_git(["-C", td, "bundle", "verify", str(bundle_path)], "git bundle verify failed")
        # `git bundle verify` checks prerequisites and refs but does not validate
        # the pack checksum, so actually unbundle into the temporary repository.
        unbundled = require_git(
            ["-C", td, "bundle", "unbundle", str(bundle_path)],
            "git bundle unbundle failed",
        )
        unbundled_refs: dict[str, str] = {}
        for line in unbundled.stdout.splitlines():
            line = line.strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) != 2:
                raise HandoffError(f"unexpected git bundle unbundle output: {line!r}")
            sha, ref = parts
            unbundled_refs[ref] = sha
        if unbundled_refs != refs:
            raise HandoffError("bundle refs changed between list-heads and unbundle")
        require_git(
            ["-C", td, "cat-file", "-e", f"{commit}^{{commit}}"],
            "bundle is missing the manifest commit",
        )


def validate_manifest(data: Any) -> dict[str, Any]:
    def fail(message: str) -> None:
        raise HandoffError(f"invalid manifest: {message}")

    if not isinstance(data, dict):
        fail("root must be a JSON object")
    if type(data.get("schema_version")) is not int or data["schema_version"] != SCHEMA_VERSION:
        fail(f"unsupported schema_version (expected {SCHEMA_VERSION})")
    if data.get("kind") != KIND:
        fail(f"kind must be {KIND!r}")
    created_at = data.get("created_at")
    if not isinstance(created_at, str) or not created_at.strip():
        fail("created_at must be a non-empty string")

    bundle = data.get("bundle")
    if not isinstance(bundle, dict):
        fail("bundle must be an object")
    bundle_file = bundle.get("file")
    if (
        not isinstance(bundle_file, str)
        or not bundle_file
        or bundle_file in (".", "..")
        or Path(bundle_file).name != bundle_file
        or "/" in bundle_file
        or "\\" in bundle_file
    ):
        fail("bundle.file must be a plain filename")
    bundle_bytes = bundle.get("bytes")
    if type(bundle_bytes) is not int or bundle_bytes < 0:
        fail("bundle.bytes must be a non-negative integer")
    bundle_sha = bundle.get("sha256")
    if not isinstance(bundle_sha, str) or not SHA256_RE.match(bundle_sha):
        fail("bundle.sha256 must be 64 lowercase hexadecimal characters")

    head = data.get("head")
    if not isinstance(head, dict):
        fail("head must be an object")
    commit = head.get("commit")
    if not isinstance(commit, str) or not COMMIT_RE.match(commit):
        fail("head.commit must be a valid Git commit id")
    branch = head.get("branch")
    detached = head.get("detached")
    if type(detached) is not bool:
        fail("head.detached must be a boolean")
    if branch is not None:
        if not isinstance(branch, str) or not is_valid_branch_name(branch):
            fail("head.branch must be null or a valid branch name")
    if detached != (branch is None):
        fail("head.detached must agree with whether head.branch is null")

    contents = data.get("contents")
    if not isinstance(contents, dict):
        fail("contents must be an object")
    if contents.get("full_history_reachable_from_head") is not True:
        fail("contents.full_history_reachable_from_head must be true")
    for key in ("includes_remotes", "includes_credentials", "includes_uncommitted_files"):
        if contents.get(key) is not False:
            fail(f"contents.{key} must be false")
    if type(contents.get("source_worktree_clean")) is not bool:
        fail("contents.source_worktree_clean must be a boolean")

    return data


def resolve_package_bundle(package: Path, bundle_file: str) -> Path:
    candidate = package / bundle_file
    if candidate.is_symlink():
        raise HandoffError(f"bundle must not be a symbolic link: {candidate}")
    if not candidate.is_file():
        raise HandoffError(f"bundle file not found in package: {bundle_file}")
    try:
        if candidate.resolve().parent != package.resolve():
            raise HandoffError(f"bundle file escapes the package directory: {bundle_file}")
    except OSError as exc:
        raise HandoffError(f"could not resolve bundle path {candidate}: {exc}") from exc
    return candidate


def verify_package(package: Path) -> dict[str, Any]:
    if not package.exists():
        raise HandoffError(f"package not found: {package}")
    if not package.is_dir():
        raise HandoffError(f"package is not a directory: {package}")

    manifest_path = package / MANIFEST_FILENAME
    if manifest_path.is_symlink():
        raise HandoffError(f"manifest must not be a symbolic link: {manifest_path}")
    if not manifest_path.is_file():
        raise HandoffError(f"manifest not found: {manifest_path}")
    try:
        raw_manifest = manifest_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise HandoffError(f"could not read manifest: {exc}") from exc
    try:
        parsed = json.loads(raw_manifest)
    except json.JSONDecodeError as exc:
        raise HandoffError(f"manifest is not valid JSON: {exc}") from exc

    manifest = validate_manifest(parsed)
    bundle_file = manifest["bundle"]["file"]
    expected_bytes = manifest["bundle"]["bytes"]
    expected_sha = manifest["bundle"]["sha256"]
    commit = manifest["head"]["commit"]
    branch = manifest["head"]["branch"]

    bundle_path = resolve_package_bundle(package, bundle_file)
    actual_bytes, actual_sha = sha256_file(bundle_path)
    if actual_bytes != expected_bytes:
        raise HandoffError(
            f"bundle size mismatch: manifest says {expected_bytes} bytes, file has {actual_bytes}"
        )
    if actual_sha != expected_sha:
        raise HandoffError(
            f"bundle SHA-256 mismatch: expected {expected_sha}, got {actual_sha}"
        )

    inspect_bundle(bundle_path, commit, branch)
    return {
        "manifest": manifest,
        "bundle_path": bundle_path,
        "commit": commit,
        "branch": branch,
        "sha256": actual_sha,
    }


def build_manifest(
    *,
    commit: str,
    branch: str | None,
    bundle_bytes: int,
    bundle_sha256: str,
    source_worktree_clean: bool,
) -> dict[str, Any]:
    return {
        "schema_version": SCHEMA_VERSION,
        "kind": KIND,
        "created_at": utc_now(),
        "bundle": {
            "file": BUNDLE_FILENAME,
            "bytes": bundle_bytes,
            "sha256": bundle_sha256,
        },
        "head": {
            "commit": commit,
            "branch": branch,
            "detached": branch is None,
        },
        "contents": {
            "full_history_reachable_from_head": True,
            "includes_remotes": False,
            "includes_credentials": False,
            "includes_uncommitted_files": False,
            "source_worktree_clean": source_worktree_clean,
        },
    }


def export_package(repo_arg: str, out_arg: str, *, allow_dirty: bool = False) -> tuple[dict[str, Any], Path]:
    repo = absolute_path(repo_arg)
    out = absolute_path(out_arg)

    top_proc = run_git(["-C", str(repo), "rev-parse", "--show-toplevel"])
    if top_proc.returncode != 0:
        detail = top_proc.stderr.strip() or top_proc.stdout.strip() or "not a working tree"
        raise HandoffError(f"not a Git working tree: {repo}: {detail}")
    repo_root = Path(top_proc.stdout.strip())

    commit = require_git(
        ["-C", str(repo_root), "rev-parse", "--verify", "HEAD^{commit}"],
        "could not resolve current committed HEAD",
    ).stdout.strip()

    symbolic = run_git(["-C", str(repo_root), "symbolic-ref", "-q", "HEAD"])
    if symbolic.returncode == 0:
        head_ref = symbolic.stdout.strip()
        if not head_ref.startswith("refs/heads/"):
            raise HandoffError(f"unsupported HEAD symbolic ref: {head_ref}")
        branch: str | None = head_ref[len("refs/heads/") :]
        if not is_valid_branch_name(branch):
            raise HandoffError(f"unsupported branch name for handoff: {branch!r}")
    elif symbolic.returncode == 1:
        head_ref = None
        branch = None
    else:
        detail = symbolic.stderr.strip() or symbolic.stdout.strip() or "unknown error"
        raise HandoffError(f"could not determine HEAD state: {detail}")

    status = require_git(
        [
            "-C",
            str(repo_root),
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
        "could not check working tree status",
    )
    source_clean = not status.stdout.strip()
    if not source_clean and not allow_dirty:
        raise HandoffError(
            "source working tree has uncommitted changes or untracked files; "
            "commit or stash them, or pass --allow-dirty to export committed HEAD only "
            "(uncommitted files are never included)"
        )

    ensure_output_available(out)
    try:
        out.parent.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise HandoffError(f"could not create output parent directory for {out}: {exc}") from exc

    tmp_parent = Path(
        tempfile.mkdtemp(prefix=f".{out.name}.handoff-", dir=str(out.parent))
    )
    moved = False
    try:
        bundle_path = tmp_parent / BUNDLE_FILENAME
        bundle_refs = [head_ref, "HEAD"] if head_ref is not None else ["HEAD"]
        require_git(
            ["-C", str(repo_root), "bundle", "create", str(bundle_path), *bundle_refs],
            "git bundle create failed",
        )
        inspect_bundle(bundle_path, commit, branch)

        bundle_bytes, bundle_sha = sha256_file(bundle_path)
        manifest = build_manifest(
            commit=commit,
            branch=branch,
            bundle_bytes=bundle_bytes,
            bundle_sha256=bundle_sha,
            source_worktree_clean=source_clean,
        )
        manifest_text = json.dumps(manifest, indent=2) + "\n"
        try:
            (tmp_parent / MANIFEST_FILENAME).write_text(manifest_text, encoding="utf-8")
        except OSError as exc:
            raise HandoffError(f"could not write manifest: {exc}") from exc

        ensure_output_available(out)
        if out.exists():
            out.rmdir()
        os.rename(tmp_parent, out)
        moved = True
    except OSError as exc:
        raise HandoffError(f"could not finalize handoff package at {out}: {exc}") from exc
    finally:
        if not moved:
            shutil.rmtree(tmp_parent, ignore_errors=True)

    return manifest, out


def import_package(package_arg: str, dest_arg: str) -> dict[str, Any]:
    package = absolute_path(package_arg)
    dest = absolute_path(dest_arg)
    verified = verify_package(package)
    commit = verified["commit"]
    branch = verified["branch"]
    bundle_path = verified["bundle_path"]
    manifest = verified["manifest"]

    validate_destination(dest)
    try:
        dest.parent.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise HandoffError(f"could not create destination parent directory for {dest}: {exc}") from exc

    tmp_parent = Path(
        tempfile.mkdtemp(prefix=f".{dest.name}.handoff-", dir=str(dest.parent))
    )
    try:
        tmp_repo = tmp_parent / "repo"
        template = tmp_parent / "empty-template"
        template.mkdir()

        require_git(
            [
                "-c",
                "advice.detachedHead=false",
                "init",
                "-q",
                f"--template={template}",
                str(tmp_repo),
            ],
            "could not initialize destination repository",
        )

        source_ref = f"refs/heads/{branch}" if branch is not None else "HEAD"
        require_git(
            [
                "-C",
                str(tmp_repo),
                "fetch",
                "--quiet",
                "--no-tags",
                str(bundle_path),
                f"{source_ref}:refs/handoff/import",
            ],
            "could not fetch verified bundle",
        )

        if branch is not None:
            require_git(
                [
                    "-c",
                    "advice.detachedHead=false",
                    "-C",
                    str(tmp_repo),
                    "checkout",
                    "--quiet",
                    "-b",
                    branch,
                    commit,
                ],
                "could not check out exported branch",
            )
        else:
            require_git(
                [
                    "-c",
                    "advice.detachedHead=false",
                    "-C",
                    str(tmp_repo),
                    "checkout",
                    "--quiet",
                    "--detach",
                    commit,
                ],
                "could not check out detached HEAD",
            )

        require_git(
            ["-C", str(tmp_repo), "update-ref", "-d", "refs/handoff/import"],
            "could not clean up temporary import ref",
        )
        try:
            (tmp_repo / ".git" / "FETCH_HEAD").unlink(missing_ok=True)
        except OSError:
            pass

        actual_commit = require_git(
            ["-C", str(tmp_repo), "rev-parse", "HEAD"],
            "could not verify imported HEAD",
        ).stdout.strip()
        if actual_commit != commit:
            raise HandoffError(
                f"imported HEAD {actual_commit} does not match manifest commit {commit}"
            )

        imported_head = run_git(["-C", str(tmp_repo), "symbolic-ref", "-q", "HEAD"])
        if branch is None:
            if imported_head.returncode == 0:
                raise HandoffError("expected detached HEAD after import, but HEAD is on a branch")
        else:
            expected_ref = f"refs/heads/{branch}"
            if imported_head.returncode != 0 or imported_head.stdout.strip() != expected_ref:
                got = imported_head.stdout.strip() or "detached HEAD"
                raise HandoffError(
                    f"expected imported branch {expected_ref}, got {got}"
                )

        remotes = require_git(
            ["-C", str(tmp_repo), "remote"],
            "could not inspect imported repository remotes",
        ).stdout.strip()
        if remotes:
            raise HandoffError(f"imported repository unexpectedly has remotes: {remotes}")

        status = require_git(
            [
                "-C",
                str(tmp_repo),
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
            ],
            "could not check imported working tree status",
        ).stdout.strip()
        if status:
            raise HandoffError("imported working tree is unexpectedly not clean")

        validate_destination(dest)
        if dest.exists():
            dest.rmdir()
        os.rename(tmp_repo, dest)
    except OSError as exc:
        raise HandoffError(f"could not finalize imported repository at {dest}: {exc}") from exc
    finally:
        shutil.rmtree(tmp_parent, ignore_errors=True)

    return {
        "dest": dest,
        "commit": commit,
        "branch": branch,
        "manifest": manifest,
    }



def validate_host_alias(host: str) -> str:
    if not isinstance(host, str) or not SSH_HOST_RE.fullmatch(host):
        raise HandoffError(
            "host must be a plain SSH host alias (letters, digits, '.', '_', '-'; "
            "no user@, whitespace, shell syntax, or leading '-')"
        )
    return host


def validate_remote_path(raw: str, option: str) -> str:
    if not isinstance(raw, str) or not raw.startswith("/"):
        raise HandoffError(f"{option} must be an absolute remote path starting with '/'")
    if any(ord(char) < 32 or ord(char) == 127 for char in raw):
        raise HandoffError(f"{option} must not contain control characters or newlines")
    if raw == "/":
        raise HandoffError(f"{option} must name a path below '/', not '/' itself")
    return raw


def validate_remote_python(raw: str) -> str:
    if not isinstance(raw, str) or not raw or raw.startswith("-"):
        raise HandoffError("--remote-python must be a non-empty program name or path")
    if any(ord(char) < 32 or ord(char) == 127 for char in raw):
        raise HandoffError("--remote-python must not contain control characters or newlines")
    return raw


def ssh_options() -> list[str]:
    return list(SSH_OPTIONS)


def ssh_command(host: str, remote_command: str) -> list[str]:
    return ["ssh", *ssh_options(), host, remote_command]


def _require_ssh_executable() -> str:
    exe = shutil.which("ssh")
    if not exe:
        raise HandoffError("ssh executable not found on PATH")
    return exe


def run_ssh(
    host: str,
    remote_command: str,
    *,
    stdin: Any = None,
    timeout: int = SSH_TIMEOUT_SECONDS,
) -> subprocess.CompletedProcess[str]:
    exe = _require_ssh_executable()
    try:
        return subprocess.run(
            [exe, *ssh_options(), host, remote_command],
            stdin=stdin if stdin is not None else subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        raise HandoffError(f"ssh command timed out after {timeout}s") from exc
    except OSError as exc:
        raise HandoffError(f"could not run ssh: {exc}") from exc


def require_ssh(
    host: str,
    remote_command: str,
    context: str,
    *,
    stdin: Any = None,
) -> subprocess.CompletedProcess[str]:
    proc = run_ssh(host, remote_command, stdin=stdin)
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit status {proc.returncode}"
        raise HandoffError(f"{context}: {detail}")
    return proc


def _cleanup_remote_stage(host: str, stage: str, remote_python: str) -> str | None:
    command = shlex.join([remote_python, "-c", _REMOTE_CLEANUP_CODE, stage])
    try:
        proc = run_ssh(host, command)
    except HandoffError as exc:
        return str(exc)
    if proc.returncode != 0:
        return proc.stderr.strip() or proc.stdout.strip() or f"exit status {proc.returncode}"
    return None


def transfer_package(
    package_arg: str,
    host_arg: str,
    remote_script_arg: str,
    remote_dest_arg: str,
    *,
    remote_python_arg: str = "python3",
    dry_run: bool = False,
) -> dict[str, Any]:
    host = validate_host_alias(host_arg)
    remote_script = validate_remote_path(remote_script_arg, "--remote-script")
    remote_dest = validate_remote_path(remote_dest_arg, "--remote-dest")
    remote_python = validate_remote_python(remote_python_arg)
    package = absolute_path(package_arg)

    # Verify locally before connecting or uploading anything. Only the manifest
    # and the verified bundle are uploaded; unrelated package files are ignored.
    verified = verify_package(package)
    manifest = verified["manifest"]
    bundle_file = manifest["bundle"]["file"]
    if bundle_file != BUNDLE_FILENAME:
        raise HandoffError("SSH transfer requires the exported project.bundle filename")
    uploads = [
        (MANIFEST_FILENAME, package / MANIFEST_FILENAME),
        (bundle_file, verified["bundle_path"]),
    ]

    stage_placeholder = "<remote-temp-package>"
    prefix = f"git-handoff-{secrets.token_hex(16)}-"
    create_command = shlex.join([remote_python, "-c", _REMOTE_MKTEMP_CODE, prefix])
    if dry_run:
        print(f"dry-run: verified local package {package}")
        print(f"dry-run: {shlex.join(ssh_command(host, create_command))}")
        for remote_name, local_path in uploads:
            target = f"{stage_placeholder}/{remote_name}"
            upload_command = shlex.join(
                [remote_python, "-c", _REMOTE_UPLOAD_CODE, target]
            )
            print(
                f"dry-run: {shlex.join(ssh_command(host, upload_command))} "
                f"< {local_path}"
            )
        verify_command = shlex.join(
            [remote_python, remote_script, "verify", "--package", stage_placeholder]
        )
        print(f"dry-run: {shlex.join(ssh_command(host, verify_command))}")
        import_command = shlex.join(
            [
                remote_python,
                remote_script,
                "import",
                "--package",
                stage_placeholder,
                "--dest",
                remote_dest,
            ]
        )
        print(f"dry-run: {shlex.join(ssh_command(host, import_command))}")
        cleanup_command = shlex.join(
            [remote_python, "-c", _REMOTE_CLEANUP_CODE, stage_placeholder]
        )
        print(f"dry-run: {shlex.join(ssh_command(host, cleanup_command))}")
        return {
            "dry_run": True,
            "host": host,
            "package": package,
            "remote_dest": remote_dest,
            "commit": verified["commit"],
            "branch": verified["branch"],
            "sha256": verified["sha256"],
        }

    _require_ssh_executable()
    proc = require_ssh(
        host,
        create_command,
        "could not create remote staging directory",
    )
    lines = proc.stdout.splitlines()
    if len(lines) != 1:
        raise HandoffError(
            f"unexpected remote staging directory output: {proc.stdout.strip()!r}"
        )
    stage = lines[0].strip()
    if (
        not stage.startswith("/")
        or not Path(stage).name.startswith(prefix)
        or ".." in Path(stage).parts
        or any(ord(char) < 32 or ord(char) == 127 for char in stage)
    ):
        raise HandoffError(f"unsafe remote staging directory returned by host: {stage!r}")

    try:
        for remote_name, local_path in uploads:
            target = f"{stage}/{remote_name}"
            upload_command = shlex.join(
                [remote_python, "-c", _REMOTE_UPLOAD_CODE, target]
            )
            try:
                with local_path.open("rb") as handle:
                    require_ssh(
                        host,
                        upload_command,
                        f"could not upload {remote_name} to {host}",
                        stdin=handle,
                    )
            except OSError as exc:
                raise HandoffError(f"could not read {local_path}: {exc}") from exc

        verify_command = shlex.join(
            [remote_python, remote_script, "verify", "--package", stage]
        )
        require_ssh(host, verify_command, f"remote package verification failed on {host}")

        import_command = shlex.join(
            [
                remote_python,
                remote_script,
                "import",
                "--package",
                stage,
                "--dest",
                remote_dest,
            ]
        )
        require_ssh(host, import_command, f"remote import failed on {host}")
    except BaseException:
        cleanup_error = _cleanup_remote_stage(host, stage, remote_python)
        if cleanup_error is not None:
            print(
                f"warning: could not remove remote staging directory {stage} on {host}: "
                f"{cleanup_error}",
                file=sys.stderr,
            )
        raise
    else:
        cleanup_error = _cleanup_remote_stage(host, stage, remote_python)
        if cleanup_error is not None:
            raise HandoffError(
                f"remote import succeeded but could not remove staging directory "
                f"{stage} on {host}: {cleanup_error}"
            )

    return {
        "dry_run": False,
        "host": host,
        "package": package,
        "remote_dest": remote_dest,
        "commit": verified["commit"],
        "branch": verified["branch"],
        "sha256": verified["sha256"],
    }


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="handoff.py",
        description=(
            "User-initiated Git project handoff using git bundle, a JSON manifest, "
            "SHA-256 verification, and optional explicit SSH transfer."
        ),
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    export_parser = subparsers.add_parser(
        "export", help="export the current committed HEAD into a handoff package"
    )
    export_parser.add_argument(
        "--repo",
        default=".",
        help="Git working tree to export (default: current directory)",
    )
    export_parser.add_argument(
        "--out",
        required=True,
        help="output package directory (must be absent or empty)",
    )
    export_parser.add_argument(
        "--allow-dirty",
        action="store_true",
        help=(
            "allow exporting HEAD when the working tree is dirty; "
            "uncommitted and untracked files are still never included"
        ),
    )

    verify_parser = subparsers.add_parser(
        "verify", help="verify a handoff package's manifest, checksum, and bundle"
    )
    verify_parser.add_argument("--package", required=True, help="handoff package directory")

    import_parser = subparsers.add_parser(
        "import", help="verify a handoff package and import it into a fresh destination"
    )
    import_parser.add_argument("--package", required=True, help="handoff package directory")
    import_parser.add_argument(
        "--dest",
        required=True,
        help="destination repository directory (must be absent or empty)",
    )

    transfer_parser = subparsers.add_parser(
        "transfer",
        help=(
            "verify a package locally, then over SSH upload it to a host alias, "
            "verify it there, and import it into a fresh destination"
        ),
    )
    transfer_parser.add_argument("--package", required=True, help="local handoff package directory")
    transfer_parser.add_argument(
        "--host",
        required=True,
        help="nominated SSH host alias from your SSH configuration (no user@ or shell syntax)",
    )
    transfer_parser.add_argument(
        "--remote-script",
        required=True,
        help="absolute path to an existing handoff.py on the remote host",
    )
    transfer_parser.add_argument(
        "--remote-dest",
        required=True,
        help="absolute destination repository path on the remote host (must be absent or empty)",
    )
    transfer_parser.add_argument(
        "--remote-python",
        default="python3",
        help="remote Python executable used to run handoff.py (default: python3)",
    )
    transfer_parser.add_argument(
        "--dry-run",
        action="store_true",
        help="verify locally, print the planned SSH steps, and do not connect or upload",
    )

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.command == "export":
            manifest, out = export_package(
                args.repo, args.out, allow_dirty=args.allow_dirty
            )
            head = manifest["head"]["commit"]
            branch = manifest["head"]["branch"]
            where = f"branch {branch}" if branch is not None else "detached HEAD"
            print(
                f"exported HEAD {head} ({where}) to {out} "
                f"with bundle SHA-256 {manifest['bundle']['sha256']}"
            )
        elif args.command == "verify":
            verified = verify_package(absolute_path(args.package))
            branch = verified["branch"]
            where = f"branch {branch}" if branch is not None else "detached HEAD"
            print(
                f"verified {absolute_path(args.package)}: commit {verified['commit']} "
                f"({where}), bundle SHA-256 {verified['sha256']}"
            )
        elif args.command == "import":
            imported = import_package(args.package, args.dest)
            branch = imported["branch"]
            where = f"branch {branch}" if branch is not None else "detached HEAD"
            print(
                f"imported commit {imported['commit']} ({where}) into {imported['dest']}"
            )
        elif args.command == "transfer":
            transferred = transfer_package(
                args.package,
                args.host,
                args.remote_script,
                args.remote_dest,
                remote_python_arg=args.remote_python,
                dry_run=args.dry_run,
            )
            if transferred["dry_run"]:
                print(
                    f"dry-run complete for {transferred['host']}:{transferred['remote_dest']} "
                    f"(commit {transferred['commit']}, bundle SHA-256 {transferred['sha256']}); "
                    "no SSH connection was made"
                )
            else:
                branch = transferred["branch"]
                where = f"branch {branch}" if branch is not None else "detached HEAD"
                print(
                    f"transferred commit {transferred['commit']} ({where}) to "
                    f"{transferred['host']}:{transferred['remote_dest']} and imported it "
                    f"(bundle SHA-256 {transferred['sha256']})"
                )
        else:
            parser.error(f"unknown command: {args.command}")
    except HandoffError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
