#!/usr/bin/env python3
"""Offline tests for scripts/handoff/handoff.py."""

from __future__ import annotations

import hashlib
import json
import os
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

SCRIPT = Path(__file__).with_name("handoff.py")
GIT = shutil.which("git")


@unittest.skipUnless(GIT, "git executable is required")
class HandoffTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def run_git(self, cwd: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
        proc = subprocess.run(
            [GIT, "-C", str(cwd), *args],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
            check=False,
        )
        if check and proc.returncode != 0:
            self.fail(
                f"git {' '.join(args)} failed ({proc.returncode}):\n"
                f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
            )
        return proc

    def init_repo(self, path: Path) -> Path:
        path.mkdir(parents=True, exist_ok=True)
        proc = subprocess.run(
            [GIT, "init", "-q", str(path)],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.run_git(path, "symbolic-ref", "HEAD", "refs/heads/main")
        self.run_git(path, "config", "user.name", "Handoff Test")
        self.run_git(path, "config", "user.email", "handoff@example.test")
        self.run_git(path, "config", "commit.gpgsign", "false")
        self.run_git(path, "config", "core.autocrlf", "false")
        return path

    def write(self, path: Path, text: str) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def commit_all(self, repo: Path, message: str) -> None:
        self.run_git(repo, "add", "-A")
        self.run_git(repo, "commit", "-q", "-m", message)

    def run_cli(
        self,
        *args: object,
        env: dict[str, str] | None = None,
        cwd: Path | None = None,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *[str(arg) for arg in args]],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=60,
            check=False,
            env=env,
            cwd=cwd,
        )

    def make_simple_repo(self, name: str = "source") -> tuple[Path, str]:
        repo = self.init_repo(self.tmp / name)
        self.write(repo / "README.txt", "hello handoff\n")
        self.write(repo / "src" / "app.txt", "v1\n")
        self.commit_all(repo, "initial commit")
        head = self.run_git(repo, "rev-parse", "HEAD").stdout.strip()
        return repo, head

    def export_simple_package(self, name: str = "package") -> tuple[Path, str, dict]:
        repo, head = self.make_simple_repo(f"{name}-repo")
        package = self.tmp / name
        result = self.run_cli("export", "--repo", repo, "--out", package)
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads((package / "manifest.json").read_text(encoding="utf-8"))
        return package, head, manifest


    def install_fake_ssh(self, *, corrupt_bundle: bool = False) -> tuple[dict[str, str], Path]:
        """Create an offline fake ssh executable that runs commands through /bin/sh."""
        bin_dir = self.tmp / "fake-ssh-bin"
        bin_dir.mkdir(exist_ok=True)
        log_path = self.tmp / "fake-ssh.log"
        fake_ssh = bin_dir / "ssh"
        fake_ssh.write_text(
            """#!/usr/bin/env python3
import json
import os
import shlex
import subprocess
import sys

args = sys.argv[1:]
options = []
tty_disabled = False
host = None
index = 0
while index < len(args) and host is None:
    arg = args[index]
    if arg == "-T":
        tty_disabled = True
        index += 1
    elif arg == "-o":
        options.append(args[index + 1])
        index += 2
    elif arg.startswith("-"):
        print(f"fake ssh: unexpected option {arg}", file=sys.stderr)
        sys.exit(255)
    else:
        host = arg
        index += 1
if host is None:
    print("fake ssh: missing host", file=sys.stderr)
    sys.exit(255)
command = " ".join(args[index:])
allowed_host = os.environ.get("HANDOFF_FAKE_SSH_ALLOWED_HOST")
if allowed_host and host != allowed_host:
    print(f"fake ssh: unexpected host {host!r}", file=sys.stderr)
    sys.exit(255)
log_path = os.environ.get("HANDOFF_FAKE_SSH_LOG")
if log_path:
    with open(log_path, "a", encoding="utf-8") as log:
        print(json.dumps({
            "args": args,
            "host": host,
            "options": options,
            "tty_disabled": tty_disabled,
            "command": command,
        }), file=log)
if "HANDOFF_FAKE_STAGE" in os.environ:
    print(os.environ["HANDOFF_FAKE_STAGE"])
    sys.exit(0)
corrupt = os.environ.get("HANDOFF_FAKE_SSH_CORRUPT_BUNDLE") == "1"
corrupt_target = None
if corrupt:
    try:
        tokens = shlex.split(command)
    except ValueError:
        tokens = []
    if (
        len(tokens) >= 4
        and "O_EXCL" in command
        and tokens[-1].endswith("/project.bundle")
    ):
        corrupt_target = tokens[-1]
result = subprocess.run(
    ["/bin/sh", "-c", command],
    stdin=sys.stdin.buffer,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
)
sys.stdout.buffer.write(result.stdout)
sys.stderr.buffer.write(result.stderr)
if corrupt_target and result.returncode == 0:
    with open(corrupt_target, "rb") as handle:
        data = bytearray(handle.read())
    data[-1] ^= 0xFF
    with open(corrupt_target, "wb") as handle:
        handle.write(data)
sys.exit(result.returncode)
""",
            encoding="utf-8",
        )
        fake_ssh.chmod(fake_ssh.stat().st_mode | stat.S_IXUSR)
        env = os.environ.copy()
        env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
        env["HANDOFF_FAKE_SSH_LOG"] = str(log_path)
        env["HANDOFF_FAKE_SSH_ALLOWED_HOST"] = "handoff-test-host"
        if corrupt_bundle:
            env["HANDOFF_FAKE_SSH_CORRUPT_BUNDLE"] = "1"
        return env, log_path

    def read_fake_ssh_log(self, log_path: Path) -> list[dict]:
        if not log_path.exists():
            return []
        return [
            json.loads(line)
            for line in log_path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]

    def verify_fake_ssh_security(self, invocations: list[dict]) -> None:
        self.assertTrue(invocations)
        for invocation in invocations:
            self.assertEqual(invocation["host"], "handoff-test-host")
            self.assertTrue(invocation["tty_disabled"])
            self.assertIn("StrictHostKeyChecking=yes", invocation["options"])
            self.assertIn("BatchMode=yes", invocation["options"])
            self.assertIn("ForwardAgent=no", invocation["options"])
            self.assertIn("ClearAllForwardings=yes", invocation["options"])
            self.assertNotIn("-A", invocation["args"])
            self.assertNotIn("-i", invocation["args"])

    def test_inherited_git_settings_cannot_redirect_import(self) -> None:
        package, head, _ = self.export_simple_package()
        dest = self.tmp / "restored"
        with patch.dict(os.environ, {
            "GIT_DIR": str(self.tmp / "other.git"),
            "GIT_WORK_TREE": str(self.tmp / "elsewhere"),
            "GIT_CONFIG_COUNT": "1",
            "GIT_CONFIG_KEY_0": "remote.unwanted.url",
            "GIT_CONFIG_VALUE_0": "https://example.invalid/other",
        }):
            result = self.run_cli("import", "--package", package, "--dest", dest)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.run_git(dest, "rev-parse", "HEAD").stdout.strip(), head)
        self.assertFalse((self.tmp / "other.git").exists())
        self.assertFalse((self.tmp / "elsewhere").exists())

    def test_round_trip_preserves_committed_head_branch_history_and_excludes_remotes(self) -> None:
        repo = self.init_repo(self.tmp / "source")
        self.write(repo / "README.txt", "first\n")
        self.write(repo / "src" / "app.txt", "v1\n")
        self.commit_all(repo, "first commit")
        self.run_git(repo, "checkout", "-q", "-b", "feature/handoff")
        self.write(repo / "src" / "app.txt", "v2\n")
        self.write(repo / "notes.txt", "second\n")
        self.commit_all(repo, "second commit")
        head = self.run_git(repo, "rev-parse", "HEAD").stdout.strip()

        secret_token = "super-secret-token-123"
        remote_url = f"https://alice:{secret_token}@example.invalid/private/project.git"
        self.run_git(repo, "remote", "add", "origin", remote_url)

        package = self.tmp / "package"
        exported = self.run_cli("export", "--repo", repo, "--out", package)
        self.assertEqual(exported.returncode, 0, exported.stderr)

        self.assertEqual(
            sorted(p.name for p in package.iterdir()),
            ["manifest.json", "project.bundle"],
        )
        manifest_text = (package / "manifest.json").read_text(encoding="utf-8")
        manifest = json.loads(manifest_text)
        bundle_path = package / "project.bundle"
        bundle_bytes = bundle_path.read_bytes()

        self.assertEqual(manifest["schema_version"], 1)
        self.assertEqual(manifest["kind"], "git-project-handoff")
        self.assertRegex(manifest["created_at"], r"^\d{4}-\d{2}-\d{2}T.*Z$")
        self.assertEqual(manifest["bundle"]["file"], "project.bundle")
        self.assertEqual(manifest["bundle"]["bytes"], len(bundle_bytes))
        self.assertEqual(
            manifest["bundle"]["sha256"],
            hashlib.sha256(bundle_bytes).hexdigest(),
        )
        self.assertEqual(manifest["head"]["commit"], head)
        self.assertEqual(manifest["head"]["branch"], "feature/handoff")
        self.assertFalse(manifest["head"]["detached"])
        self.assertTrue(manifest["contents"]["full_history_reachable_from_head"])
        self.assertFalse(manifest["contents"]["includes_remotes"])
        self.assertFalse(manifest["contents"]["includes_credentials"])
        self.assertFalse(manifest["contents"]["includes_uncommitted_files"])
        self.assertTrue(manifest["contents"]["source_worktree_clean"])

        # The manifest and bundle must not carry remote credentials or source paths.
        self.assertNotIn(secret_token, manifest_text)
        self.assertNotIn("example.invalid", manifest_text)
        self.assertNotIn(str(repo), manifest_text)
        self.assertNotIn(secret_token.encode(), bundle_bytes)
        self.assertNotIn(b"example.invalid", bundle_bytes)

        verified = self.run_cli("verify", "--package", package)
        self.assertEqual(verified.returncode, 0, verified.stderr)
        self.assertIn(head, verified.stdout)
        self.assertIn("feature/handoff", verified.stdout)

        dest = self.tmp / "imported"
        imported = self.run_cli("import", "--package", package, "--dest", dest)
        self.assertEqual(imported.returncode, 0, imported.stderr)
        self.assertIn(head, imported.stdout)

        self.assertEqual(self.run_git(dest, "rev-parse", "HEAD").stdout.strip(), head)
        self.assertEqual(
            self.run_git(dest, "symbolic-ref", "-q", "--short", "HEAD").stdout.strip(),
            "feature/handoff",
        )
        self.assertEqual(
            self.run_git(dest, "log", "--format=%s").stdout.splitlines(),
            ["second commit", "first commit"],
        )
        self.assertEqual(self.run_git(dest, "remote").stdout.strip(), "")
        self.assertEqual(
            self.run_git(dest, "status", "--porcelain=v1", "--untracked-files=all").stdout,
            "",
        )
        self.assertEqual((dest / "README.txt").read_text(encoding="utf-8"), "first\n")
        self.assertEqual((dest / "src" / "app.txt").read_text(encoding="utf-8"), "v2\n")
        self.assertEqual((dest / "notes.txt").read_text(encoding="utf-8"), "second\n")

        imported_config = (dest / ".git" / "config").read_text(encoding="utf-8")
        self.assertNotIn("[remote", imported_config)
        self.assertNotIn(secret_token, imported_config)
        self.assertNotIn("example.invalid", imported_config)

    def test_detached_head_round_trip(self) -> None:
        repo, head = self.make_simple_repo("detached")
        self.run_git(repo, "checkout", "-q", "--detach", head)
        package = self.tmp / "detached-package"
        exported = self.run_cli("export", "--repo", repo, "--out", package)
        self.assertEqual(exported.returncode, 0, exported.stderr)
        manifest = json.loads((package / "manifest.json").read_text(encoding="utf-8"))
        self.assertIsNone(manifest["head"]["branch"])
        self.assertTrue(manifest["head"]["detached"])

        dest = self.tmp / "detached-import"
        imported = self.run_cli("import", "--package", package, "--dest", dest)
        self.assertEqual(imported.returncode, 0, imported.stderr)
        self.assertEqual(self.run_git(dest, "rev-parse", "HEAD").stdout.strip(), head)
        symbolic = self.run_git(dest, "symbolic-ref", "-q", "HEAD", check=False)
        self.assertNotEqual(symbolic.returncode, 0)
        self.assertEqual(self.run_git(dest, "remote").stdout.strip(), "")

    def test_corrupted_bundle_and_tampered_manifest_are_rejected(self) -> None:
        package, _head, _manifest = self.export_simple_package()

        corrupted = self.tmp / "corrupted-package"
        shutil.copytree(package, corrupted)
        bundle = corrupted / "project.bundle"
        data = bytearray(bundle.read_bytes())
        data[-1] ^= 0xFF
        bundle.write_bytes(bytes(data))

        verified = self.run_cli("verify", "--package", corrupted)
        self.assertNotEqual(verified.returncode, 0)
        self.assertIn("sha-256", verified.stderr.lower())

        corrupted_dest = self.tmp / "corrupted-dest"
        imported = self.run_cli("import", "--package", corrupted, "--dest", corrupted_dest)
        self.assertNotEqual(imported.returncode, 0)
        self.assertFalse(corrupted_dest.exists())

        # Even if a manifest checksum matches a corrupted bundle, unpacking it fails.
        forged = self.tmp / "forged-checksum-package"
        shutil.copytree(corrupted, forged)
        forged_bundle = forged / "project.bundle"
        forged_bytes = forged_bundle.read_bytes()
        forged_manifest_path = forged / "manifest.json"
        forged_manifest = json.loads(forged_manifest_path.read_text(encoding="utf-8"))
        forged_manifest["bundle"]["sha256"] = hashlib.sha256(forged_bytes).hexdigest()
        forged_manifest["bundle"]["bytes"] = len(forged_bytes)
        forged_manifest_path.write_text(
            json.dumps(forged_manifest, indent=2) + "\n", encoding="utf-8"
        )
        verified_forged = self.run_cli("verify", "--package", forged)
        self.assertNotEqual(verified_forged.returncode, 0)
        self.assertIn("bundle", verified_forged.stderr.lower())

        tampered = self.tmp / "tampered-manifest-package"
        shutil.copytree(package, tampered)
        tampered_manifest_path = tampered / "manifest.json"
        tampered_manifest = json.loads(tampered_manifest_path.read_text(encoding="utf-8"))
        tampered_manifest["head"]["commit"] = "0" * 40
        tampered_manifest_path.write_text(
            json.dumps(tampered_manifest, indent=2) + "\n", encoding="utf-8"
        )
        verified_tampered = self.run_cli("verify", "--package", tampered)
        self.assertNotEqual(verified_tampered.returncode, 0)
        tampered_dest = self.tmp / "tampered-dest"
        imported_tampered = self.run_cli(
            "import", "--package", tampered, "--dest", tampered_dest
        )
        self.assertNotEqual(imported_tampered.returncode, 0)
        self.assertFalse(tampered_dest.exists())

        malformed = self.tmp / "malformed-manifest-package"
        shutil.copytree(package, malformed)
        (malformed / "manifest.json").write_text("{not json\n", encoding="utf-8")
        verified_malformed = self.run_cli("verify", "--package", malformed)
        self.assertNotEqual(verified_malformed.returncode, 0)
        self.assertIn("json", verified_malformed.stderr.lower())

    def test_dirty_export_refused_by_default_and_allow_dirty_excludes_uncommitted(self) -> None:
        repo = self.init_repo(self.tmp / "dirty-source")
        self.write(repo / "tracked.txt", "committed\n")
        self.commit_all(repo, "committed state")
        head = self.run_git(repo, "rev-parse", "HEAD").stdout.strip()

        self.write(repo / "tracked.txt", "uncommitted change\n")
        self.write(repo / "untracked.txt", "not for handoff\n")
        self.write(repo / "staged.txt", "staged but not committed\n")
        self.run_git(repo, "add", "staged.txt")

        refused_out = self.tmp / "dirty-refused"
        refused = self.run_cli("export", "--repo", repo, "--out", refused_out)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("uncommitted", refused.stderr.lower())
        self.assertFalse(refused_out.exists())

        allowed_out = self.tmp / "dirty-allowed"
        allowed = self.run_cli(
            "export", "--repo", repo, "--out", allowed_out, "--allow-dirty"
        )
        self.assertEqual(allowed.returncode, 0, allowed.stderr)
        manifest = json.loads((allowed_out / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["head"]["commit"], head)
        self.assertFalse(manifest["contents"]["source_worktree_clean"])
        self.assertFalse(manifest["contents"]["includes_uncommitted_files"])

        dest = self.tmp / "dirty-import"
        imported = self.run_cli("import", "--package", allowed_out, "--dest", dest)
        self.assertEqual(imported.returncode, 0, imported.stderr)
        self.assertEqual(self.run_git(dest, "rev-parse", "HEAD").stdout.strip(), head)
        self.assertEqual((dest / "tracked.txt").read_text(encoding="utf-8"), "committed\n")
        self.assertFalse((dest / "untracked.txt").exists())
        self.assertFalse((dest / "staged.txt").exists())
        self.assertEqual(
            self.run_git(dest, "status", "--porcelain=v1", "--untracked-files=all").stdout,
            "",
        )

    def test_existing_destination_is_not_overwritten(self) -> None:
        package, head, _manifest = self.export_simple_package()

        dest = self.tmp / "existing-destination"
        dest.mkdir()
        existing_file = dest / "existing-work.txt"
        existing_file.write_text("precious existing work\n", encoding="utf-8")

        refused = self.run_cli("import", "--package", package, "--dest", dest)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("not empty", refused.stderr.lower())
        self.assertEqual(
            existing_file.read_text(encoding="utf-8"), "precious existing work\n"
        )
        self.assertFalse((dest / ".git").exists())

        existing_file_dest = self.tmp / "existing-file-destination"
        existing_file_dest.write_text("file work\n", encoding="utf-8")
        refused_file = self.run_cli(
            "import", "--package", package, "--dest", existing_file_dest
        )
        self.assertNotEqual(refused_file.returncode, 0)
        self.assertEqual(existing_file_dest.read_text(encoding="utf-8"), "file work\n")

        # An existing empty directory is a fresh destination.
        empty_dest = self.tmp / "empty-destination"
        empty_dest.mkdir()
        imported = self.run_cli("import", "--package", package, "--dest", empty_dest)
        self.assertEqual(imported.returncode, 0, imported.stderr)
        self.assertEqual(self.run_git(empty_dest, "rev-parse", "HEAD").stdout.strip(), head)

    def test_ssh_transfer_dry_run_does_not_connect_or_upload(self) -> None:
        package, head, manifest = self.export_simple_package()
        env, log_path = self.install_fake_ssh()
        manifest_before = (package / "manifest.json").read_bytes()

        result = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "handoff-test-host",
            "--remote-script",
            "/srv/tools/scripts/handoff/handoff.py",
            "--remote-dest",
            "/srv/projects/fresh project",
            "--dry-run",
            env=env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("dry-run", result.stdout)
        self.assertIn("no SSH connection was made", result.stdout)
        self.assertIn("StrictHostKeyChecking=yes", result.stdout)
        self.assertIn("handoff-test-host", result.stdout)
        self.assertIn("/srv/projects/fresh project", result.stdout)
        self.assertIn(head, result.stdout)
        self.assertIn(manifest["bundle"]["sha256"], result.stdout)
        self.assertEqual(self.read_fake_ssh_log(log_path), [])
        self.assertEqual((package / "manifest.json").read_bytes(), manifest_before)

        # Dry-run still validates arguments and the local package first.
        bad_host = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "-oProxyCommand=sh",
            "--remote-script",
            "/srv/tools/handoff.py",
            "--remote-dest",
            "/srv/projects/fresh",
            "--dry-run",
            env=env,
        )
        self.assertNotEqual(bad_host.returncode, 0)
        self.assertEqual(self.read_fake_ssh_log(log_path), [])

    def test_ssh_transfer_verifies_remotely_and_imports_fresh_destination(self) -> None:
        package, head, manifest = self.export_simple_package()
        # Extra package files are not part of the verified package contents and
        # must never be uploaded implicitly.
        (package / "not-uploaded.txt").write_text("do not upload\n", encoding="utf-8")
        manifest_before = (package / "manifest.json").read_bytes()
        bundle_before = (package / "project.bundle").read_bytes()

        remote_root = self.tmp / "remote-root"
        remote_root.mkdir()
        remote_dest = remote_root / "imported-project"
        env, log_path = self.install_fake_ssh()

        result = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "handoff-test-host",
            "--remote-script",
            SCRIPT,
            "--remote-dest",
            remote_dest,
            env=env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(head, result.stdout)
        self.assertIn("handoff-test-host", result.stdout)
        self.assertIn(str(remote_dest), result.stdout)
        self.assertIn(manifest["bundle"]["sha256"], result.stdout)

        self.assertEqual(self.run_git(remote_dest, "rev-parse", "HEAD").stdout.strip(), head)
        self.assertEqual(
            self.run_git(remote_dest, "symbolic-ref", "-q", "--short", "HEAD").stdout.strip(),
            "main",
        )
        self.assertEqual(self.run_git(remote_dest, "remote").stdout.strip(), "")
        self.assertEqual((remote_dest / "README.txt").read_text(encoding="utf-8"), "hello handoff\n")
        self.assertFalse((remote_dest / "not-uploaded.txt").exists())
        self.assertEqual(
            self.run_git(remote_dest, "status", "--porcelain=v1", "--untracked-files=all").stdout,
            "",
        )

        # The local package is untouched and its manifest contains no host/path data.
        self.assertEqual((package / "manifest.json").read_bytes(), manifest_before)
        self.assertEqual((package / "project.bundle").read_bytes(), bundle_before)
        manifest_text = (package / "manifest.json").read_text(encoding="utf-8")
        self.assertNotIn("handoff-test-host", manifest_text)
        self.assertNotIn(str(remote_dest), manifest_text)

        invocations = self.read_fake_ssh_log(log_path)
        self.verify_fake_ssh_security(invocations)
        commands = [entry["command"] for entry in invocations]
        self.assertEqual(len(commands), 6)
        upload_commands = [c for c in commands if "O_EXCL" in c]
        self.assertEqual(len(upload_commands), 2)
        joined_uploads = "\n".join(upload_commands)
        self.assertIn("manifest.json", joined_uploads)
        self.assertIn("project.bundle", joined_uploads)
        self.assertNotIn("not-uploaded.txt", "\n".join(commands))

        verify_index = next(i for i, c in enumerate(commands) if " verify --package " in c)
        import_index = next(
            i for i, c in enumerate(commands) if " import --package " in c
        )
        self.assertLess(verify_index, import_index)
        self.assertIn(str(remote_dest), commands[import_index])
        self.assertIn("handoff.py", commands[verify_index])
        self.assertNotIn("not-uploaded.txt", commands[import_index])

        # The remote staging package directory and bundle are removed after import.
        stage = shlex.split(commands[verify_index])[-1]
        self.assertTrue(stage.startswith("/"))
        self.assertFalse(Path(stage).exists())
        self.assertIn(stage, commands[-1])
        self.assertIn("stage.rmdir()", commands[-1])

    def test_ssh_transfer_remote_verification_failure_blocks_import_and_cleans_up(self) -> None:
        package, _head, _manifest = self.export_simple_package()
        remote_root = self.tmp / "corrupt-remote-root"
        remote_root.mkdir()
        remote_dest = remote_root / "must-not-exist"
        env, log_path = self.install_fake_ssh(corrupt_bundle=True)

        result = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "handoff-test-host",
            "--remote-script",
            SCRIPT,
            "--remote-dest",
            remote_dest,
            env=env,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("remote package verification failed", result.stderr)
        self.assertIn("sha-256", result.stderr.lower())
        self.assertFalse(remote_dest.exists())

        invocations = self.read_fake_ssh_log(log_path)
        self.verify_fake_ssh_security(invocations)
        commands = [entry["command"] for entry in invocations]
        self.assertTrue(any(" verify --package " in c for c in commands))
        self.assertFalse(any(" import --package " in c for c in commands))
        self.assertIn("stage.rmdir()", commands[-1])
        stage = shlex.split(
            next(c for c in commands if " verify --package " in c)
        )[-1]
        self.assertFalse(Path(stage).exists())

    def test_ssh_transfer_refuses_nonempty_destination_and_cleans_up(self) -> None:
        package, _head, _manifest = self.export_simple_package()
        remote_root = self.tmp / "existing-remote-root"
        remote_dest = remote_root / "existing-project"
        remote_dest.mkdir(parents=True)
        existing_file = remote_dest / "existing-work.txt"
        existing_file.write_text("precious remote work\n", encoding="utf-8")
        env, log_path = self.install_fake_ssh()

        result = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "handoff-test-host",
            "--remote-script",
            SCRIPT,
            "--remote-dest",
            remote_dest,
            env=env,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("remote import failed", result.stderr)
        self.assertIn("not empty", result.stderr.lower())
        self.assertEqual(
            existing_file.read_text(encoding="utf-8"), "precious remote work\n"
        )
        self.assertFalse((remote_dest / ".git").exists())

        invocations = self.read_fake_ssh_log(log_path)
        self.verify_fake_ssh_security(invocations)
        commands = [entry["command"] for entry in invocations]
        self.assertIn("stage.rmdir()", commands[-1])
        stage = shlex.split(
            next(c for c in commands if " verify --package " in c)
        )[-1]
        self.assertFalse(Path(stage).exists())

    def test_ssh_transfer_quotes_remote_inputs_without_shell_interpolation(self) -> None:
        package, head, _manifest = self.export_simple_package()
        marker = self.tmp / "shell-injection-marker"
        remote_root = self.tmp / "remote root;touch shell-injection-marker 'quoted'"
        remote_root.mkdir()
        remote_script = remote_root / "handoff $script 'copy'.py"
        shutil.copy2(SCRIPT, remote_script)
        remote_dest = remote_root / "fresh destination; touch shell-injection-marker"
        env, log_path = self.install_fake_ssh()

        result = self.run_cli(
            "transfer",
            "--package",
            package,
            "--host",
            "handoff-test-host",
            "--remote-script",
            remote_script,
            "--remote-dest",
            remote_dest,
            env=env,
            cwd=self.tmp,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(marker.exists(), "remote shell interpolated an input argument")
        self.assertEqual(self.run_git(remote_dest, "rev-parse", "HEAD").stdout.strip(), head)
        self.assertEqual(
            self.run_git(remote_dest, "symbolic-ref", "-q", "--short", "HEAD").stdout.strip(),
            "main",
        )
        invocations = self.read_fake_ssh_log(log_path)
        self.verify_fake_ssh_security(invocations)
        commands = [entry["command"] for entry in invocations]
        self.assertIn(shlex.quote(str(remote_script)), "\n".join(commands))
        self.assertIn(shlex.quote(str(remote_dest)), "\n".join(commands))

    def test_unexpected_staging_path_stops_before_upload_or_cleanup(self) -> None:
        package, _, _ = self.export_simple_package()
        env, log = self.install_fake_ssh()
        env["HANDOFF_FAKE_STAGE"] = str(self.tmp / "git-handoff-unrelated")
        result = self.run_cli(
            "transfer", "--package", package, "--host", "handoff-test-host",
            "--remote-script", SCRIPT, "--remote-dest", self.tmp / "new", env=env,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsafe remote staging", result.stderr)
        self.assertEqual(len(self.read_fake_ssh_log(log)), 1)

    def test_ssh_transfer_rejects_invalid_host_and_remote_arguments_without_connecting(self) -> None:
        package, _head, _manifest = self.export_simple_package()
        env, log_path = self.install_fake_ssh()
        base = {
            "--package": package,
            "--host": "handoff-test-host",
            "--remote-script": "/srv/tools/handoff.py",
            "--remote-dest": "/srv/projects/fresh",
        }
        bad_cases = [
            {"--host": "-oProxyCommand=sh"},
            {"--host": "user@host"},
            {"--host": "host name"},
            {"--host": "host\n"},
            {"--host": "host;touch owned"},
            {"--host": "host$(id)"},
            {"--host": "host/path"},
            {"--host": "*"},
            {"--remote-script": "relative/handoff.py"},
            {"--remote-script": "/srv/tools/handoff.py\nrm"},
            {"--remote-dest": "relative/dest"},
            {"--remote-dest": "/srv/projects/fresh\rbad"},
            {"--remote-dest": "/"},
            {"--remote-python": "-c"},
            {"--remote-python": "python3\nrm"},
        ]
        for overrides in bad_cases:
            args = dict(base)
            args.update(overrides)
            argv: list[object] = ["transfer"]
            for key, value in args.items():
                argv.extend([key, value])
            result = self.run_cli(*argv, env=env)
            self.assertNotEqual(result.returncode, 0, f"expected rejection for {overrides}")
        self.assertEqual(self.read_fake_ssh_log(log_path), [])



if __name__ == "__main__":
    unittest.main()
