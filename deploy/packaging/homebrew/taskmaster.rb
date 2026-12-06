class Taskmaster < Formula
  desc "Local multi-model coding harness and orchestrator for Claude Code, Codex, Grok, Antigravity, and OpenCode"
  homepage "https://github.com/narensen/Taskmaster"
  version "2.1.0"
  license "MIT"

  on_linux do
    on_intel do
      url "https://github.com/narensen/Taskmaster/releases/download/v#{version}/taskmaster-v#{version}-x86_64-linux.tar.gz"
      # Replace with SHA-256 from taskmaster-v<version>-x86_64-linux.tar.gz.sha256 on release
      sha256 "REPLACE_WITH_RELEASE_SHA256_X86_64_LINUX"
    end

    on_arm do
      url "https://github.com/narensen/Taskmaster/releases/download/v#{version}/taskmaster-v#{version}-aarch64-linux.tar.gz"
      # Replace with SHA-256 from taskmaster-v<version>-aarch64-linux.tar.gz.sha256 on release
      sha256 "REPLACE_WITH_RELEASE_SHA256_AARCH64_LINUX"
    end
  end

  on_macos do
    url "https://github.com/narensen/Taskmaster/archive/refs/tags/v#{version}.tar.gz"
    sha256 "REPLACE_WITH_SOURCE_TARBALL_SHA256"
    depends_on "rust" => :build
    depends_on "node" => :build
  end

  def install
    if OS.linux?
      bin.install "tm-daemon", "tm-review", "tm-commons"
      bin.install "tm-flow" if File.exist?("tm-flow")
      bin.install_symlink "tm-daemon" => "taskmaster"
      bin.install_symlink "tm-daemon" => "tm"
      pkgshare.install "web" if Dir.exist?("web")
    else
      system "cargo", "build", "--release", "--locked", "-p", "tm-daemon", "-p", "tm-review", "-p", "tm-flow"
      bin.install "target/release/tm-daemon", "target/release/taskmaster", "target/release/tm-review", "target/release/tm-flow"
      bin.install_symlink "taskmaster" => "tm"
    end
  end

  def caveats
    <<~EOS
      Start Taskmaster in any git repository:
        taskmaster serve .

      For macOS desktop app installs, use the Homebrew cask (`brew install --cask taskmaster`).
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tm-daemon --version")
  end
end
