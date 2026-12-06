cask "taskmaster" do
  arch arm: "aarch64", intel: "x64"

  version "2.1.0"
  sha256 arm: "REPLACE_WITH_DMG_SHA256_AARCH64",
         intel: "REPLACE_WITH_DMG_SHA256_X64"

  url "https://github.com/narensen/Taskmaster/releases/download/v#{version}/Taskmaster_#{version}_#{arch}.dmg"
  name "Taskmaster"
  desc "Local multi-model coding harness and orchestrator"
  homepage "https://github.com/narensen/Taskmaster"

  livecheck do
    url :url
    strategy :github_latest
  end

  app "Taskmaster.app"

  zap trash: [
    "~/.taskmaster",
    "~/Library/Application Support/taskmaster",
    "~/Library/Preferences/com.taskmaster.app.plist",
  ]
end
