# Taskmaster Package Manager Distribution

## 1. One-Line Linux Installer (`x86_64` & `aarch64` / Oracle ARM64)
```sh
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
```

## 2. Cargo Binstall (`tm-daemon`, `taskmaster`)
`crates/tm-daemon/Cargo.toml` defines `[package.metadata.binstall]` pointing to the GitHub Release tarballs for Linux `x86_64` and `aarch64`:
```sh
cargo binstall tm-daemon
```

## 3. Homebrew (macOS & Linux)
Publish `homebrew/taskmaster.rb` (CLI formula) and `homebrew/taskmaster-cask.rb` (macOS desktop `.dmg`) to a tap repository (`narensen/homebrew-tap`) and update SHA-256 values from `SHA256SUMS.txt` on each `v*` release:
```sh
brew tap narensen/tap
brew install taskmaster         # CLI (Linux & macOS)
brew install --cask taskmaster  # Desktop app (macOS)
```

## 4. Winget (Windows)
Update `InstallerSha256` in `winget/Narensen.Taskmaster.yaml` from the release `.msi` checksum and submit via `wingetcreate submit`:
```powershell
winget install Narensen.Taskmaster
```
