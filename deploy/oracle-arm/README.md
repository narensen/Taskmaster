# Oracle Cloud Always-Free ARM64 VM (`Ampere A1`) Host

Run Taskmaster 24/7 on an Oracle Cloud Always-Free ARM64 instance (**4 OCPUs, 24 GB RAM, up to 200 GB boot volume — $0/month**) so your coding agents keep building, testing, and verifying PRs even when your laptop is closed, while you steer and review from your laptop or the **Taskmaster React Native mobile app**.

## Quick Setup (2 minutes)

### Option A — Automated on Instance Creation (`cloud-init.yaml`)
1. In Oracle Cloud Console, create an instance:
   - **Image:** Ubuntu 24.04 Minimal/Standard (aarch64)
   - **Shape:** `VM.Standard.A1.Flex` — **4 OCPUs, 24 GB memory** (Always Free eligible)
   - **Boot Volume:** 100–200 GB (Always Free eligible)
2. Expand **Show advanced options → Management → Cloud-init script** and paste [`cloud-init.yaml`](./cloud-init.yaml).
3. SSH into the VM once booted and connect Tailscale:
   ```bash
   sudo tailscale up --ssh
   systemctl --user restart taskmaster
   ```

### Option B — Run on an Existing Ubuntu ARM64 / x86_64 VM
```bash
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash
```
For unattended Tailscale login, pass `TAILSCALE_AUTHKEY=tskey-auth-...`. To compile from `main` instead of downloading a release tarball, pass `TASKMASTER_VERSION=source`.

## Security Model
- **Zero public HTTP port:** `setup-oracle-vm.sh` binds `tm-daemon` strictly to the private Tailscale interface and enables UFW allowing only `OpenSSH` and `tailscale0`.
- **Bubblewrap (`bwrap`) sandbox:** Automatically enables Ubuntu 24.04’s AppArmor `userns` profile for `bwrap` so ACP and worker shell sandboxes work out of the box.
- **Zero-downtime reloads:** `systemctl --user reload taskmaster` sends `SIGUSR1` (H3 holder handoff) so live coding agents continue running across daemon upgrades.

## Pairing Laptop & React Native Mobile App
1. Install Tailscale on your phone and laptop using the same tailnet.
2. Open `http://<your-vm-tailscale-name>:47737/connect` (or run `journalctl --user -u taskmaster -n 20` to read the one-time pairing code).
3. Scan the QR code in the **Taskmaster React Native mobile app** — or enable **Supabase Cloud Relay** in `/connect` for offline command queueing when away from Tailscale.
4. *(Optional)* Add this VM under **Settings → Connection → Other machines** on your laptop so you can switch between your local laptop and your 24/7 Oracle VM in one click.
