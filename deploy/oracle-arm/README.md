# Oracle Cloud Always-Free ARM64 VM (`Ampere A1`) Host

Run Taskmaster 24/7 on an Oracle Cloud Always-Free ARM64 instance (**4 OCPUs, 24 GB RAM, up to 200 GB boot volume — $0/month**) so your coding agents keep building, testing, and verifying PRs even when your laptop is closed, while you steer and review from your laptop or the **Taskmaster React Native mobile app**.

## Quick Setup (2 minutes)

### Option A — Automated on Instance Creation (`cloud-init.yaml`)
1. In Oracle Cloud Console, create an instance:
   - **Image:** Ubuntu 24.04 Minimal/Standard (aarch64)
   - **Shape:** `VM.Standard.A1.Flex` — **4 OCPUs, 24 GB memory** (Always Free eligible)
   - **Boot Volume:** 100–200 GB (Always Free eligible)
2. Expand **Show advanced options → Management → Cloud-init script** and paste [`cloud-init.yaml`](./cloud-init.yaml).
3. SSH into the VM once booted, sign in to Tailscale, and start the installed service:
   ```bash
   sudo tailscale up --ssh
   systemctl --user restart taskmaster
   ```
   The cloud-init run installs Taskmaster and enables the user service, but deliberately defers the interactive `tailscale up` login so provisioning never hangs.

### Option B — Run on an Existing Ubuntu ARM64 / x86_64 VM
Preflight is read-only: it validates the configuration and host, and never calls `sudo`, `apt-get`, `curl`, `ufw`, or `systemctl`, and never writes files.

```bash
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash -s -- --preflight
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash
```

For unattended Tailscale login, pass `TAILSCALE_AUTHKEY=tskey-auth-...` (the script never prints it). To compile from `main` instead of downloading a release tarball, pass `TASKMASTER_VERSION=source`. The daemon listens on port `8737` by default; override it with `TASKMASTER_PORT` (1024–65535). For a custom port, the service binds the validated tailnet IPv4 address directly, so Tailscale must be connected at setup time.

## Security Model
- **Zero public HTTP port:** the service binds `tm-daemon` only to the private Tailscale interface. With the default port it uses `--tailscale`; with a custom port it uses `--bind <tailscale-ipv4>:<port>` after validating the address is in `100.64.0.0/10`. If Tailscale has no tailnet address, setup fails instead of falling back to loopback or a public interface.
- **Firewall:** UFW defaults to denying incoming traffic and allows only `OpenSSH` and TCP port `8737` (or `TASKMASTER_PORT`) on `tailscale0`. If your SSH server uses a non-default port, adjust the OpenSSH rule before enabling UFW.
- **Bubblewrap (`bwrap`) sandbox:** automatically enables Ubuntu 24.04’s AppArmor `userns` profile for `bwrap` so ACP and worker shell sandboxes work out of the box.
- **Survives logout and reboot:** enables lingering for the service user and installs a systemd user unit.
- **Zero-downtime reloads:** `systemctl --user reload taskmaster` sends `SIGUSR1` (H3 holder handoff) so live coding agents continue running across daemon upgrades; the unit restarts on exit status 75.

## Pairing Laptop & React Native Mobile App
1. Install Tailscale on your phone and laptop using the same tailnet.
2. Read the one-time pairing code and link printed at startup (keep them private — the link is a bearer link to this daemon):
   ```bash
   journalctl --user -u taskmaster -n 30 --no-pager | grep -E 'taskmaster: (api|pair)'
   ```
3. On your laptop browser over Tailscale, open the printed `pair` link (for example `http://100.x.y.z:8737/pair#code=...`), or open `http://<vm-tailscale-name>:8737` and paste the code from the log into **Pair this device**. The startup code works once.
4. To pair the **Taskmaster React Native mobile app**, open **Devices** (`/connect`) on the VM in your browser, then create a one-time link or QR in **Pair a device**. This setup defaults to plain HTTP on the tailnet, which the Android app blocks outside loopback; for mobile use **Devices → Cloud Relay** (Supabase) to create a cloud phone QR, or put an HTTPS route in front of the daemon for direct pairing.
5. *(Optional)* To switch between this VM and your laptop in the web app, open **Devices → Other machines** (`/connect`) on your laptop and paste a fresh pairing link created on the VM’s Devices page (or printed by the daemon). Each pairing link works once and expires in 10 minutes.
6. Authenticate coding CLIs over SSH (or add OpenRouter under **Providers** in the app).

The setup script does not store secrets. The systemd unit lives at `~/.config/systemd/user/taskmaster.service`, and `--preflight` plus the offline shell tests in [`tests/`](./tests) safely validate the deployment without touching the host.
