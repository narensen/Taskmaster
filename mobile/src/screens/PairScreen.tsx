import React, { useEffect, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import type { ThemePalette } from "../theme";
import type { MachineProfile, MachineRole } from "../types";
import { normalizeBaseUrl, parsePairingUri } from "../store/machines";
import { TaskmasterClient } from "../transport/client";

interface PairScreenProps {
  theme: ThemePalette;
  initialLink?: string | null;
  onPaired: (machine: MachineProfile) => void;
  onCancel?: () => void;
}

export function PairScreen({ theme, initialLink, onPaired, onCancel }: PairScreenProps) {
  const [pasteInput, setPasteInput] = useState(initialLink ?? "");
  const [name, setName] = useState("Oracle ARM64 VM");
  const [role, setRole] = useState<MachineRole>("oracle-vm");
  const [directUrl, setDirectUrl] = useState("");
  const [tailscaleUrl, setTailscaleUrl] = useState("");
  const [code, setCode] = useState("");
  const [token, setToken] = useState("");
  const [supabaseUrl, setSupabaseUrl] = useState("");
  const [supabaseAnonKey, setSupabaseAnonKey] = useState("");
  const [supabaseMachineId, setSupabaseMachineId] = useState("");
  const [supabasePhoneToken, setSupabasePhoneToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!initialLink) return;
    applyLink(initialLink);
  }, [initialLink]);

  function applyLink(raw: string) {
    setPasteInput(raw);
    const parsed = parsePairingUri(raw);
    if (!parsed) return;
    if (parsed.name) setName(parsed.name);
    if (parsed.role) setRole(parsed.role);
    if (parsed.directUrl) setDirectUrl(parsed.directUrl);
    if (parsed.tailscaleUrl) setTailscaleUrl(parsed.tailscaleUrl);
    if (parsed.code) setCode(parsed.code);
    if (parsed.token) setToken(parsed.token);
    if (parsed.supabaseUrl) setSupabaseUrl(parsed.supabaseUrl);
    if (parsed.supabaseAnonKey) setSupabaseAnonKey(parsed.supabaseAnonKey);
    if (parsed.supabaseMachineId) setSupabaseMachineId(parsed.supabaseMachineId);
    if (parsed.supabasePhoneToken) setSupabasePhoneToken(parsed.supabasePhoneToken);
    setError(null);
  }

  async function handleConnect() {
    setError(null);
    const cleanDirect = directUrl.trim() ? normalizeBaseUrl(directUrl) : undefined;
    const cleanTailscale = tailscaleUrl.trim() ? normalizeBaseUrl(tailscaleUrl) : undefined;
    const hasSupabase = Boolean(
      supabaseUrl.trim() && supabaseAnonKey.trim() && supabaseMachineId.trim()
    );
    if (!cleanDirect && !cleanTailscale && !hasSupabase) {
      setError("Enter a LAN/Tailscale URL, paste a pairing link, or configure Supabase Cloud Relay.");
      return;
    }

    setBusy(true);
    try {
      const draft: MachineProfile = {
        id: `m-${Date.now().toString(36)}`,
        name: name.trim() || (role === "oracle-vm" ? "Oracle ARM64 VM" : "Laptop"),
        role,
        directUrl: cleanDirect,
        tailscaleUrl: cleanTailscale,
        token: token.trim() || undefined,
        supabaseUrl: supabaseUrl.trim() ? normalizeBaseUrl(supabaseUrl) : undefined,
        supabaseAnonKey: supabaseAnonKey.trim() || undefined,
        supabaseMachineId: supabaseMachineId.trim() || undefined,
        supabasePhoneToken: supabasePhoneToken.trim() || undefined,
        tier: "offline",
        online: false,
      };
      const client = new TaskmasterClient(draft);
      await client.refreshTier();
      if (!client.profile.token && code.trim() && (cleanDirect || cleanTailscale)) {
        await client.pairWithCode(code.trim(), "Taskmaster Mobile");
      }
      const probed = await client.refreshTier();
      onPaired(probed);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <ScrollView
      style={{ flex: 1, backgroundColor: theme.bg }}
      contentContainerStyle={styles.container}
      keyboardShouldPersistTaps="handled"
    >
      <View style={styles.headerRow}>
        <View style={{ flex: 1 }}>
          <Text style={[styles.title, { color: theme.ink }]}>Pair a Machine</Text>
          <Text style={[styles.subtitle, { color: theme.muted }]}>
            Connect your laptop or always-on Oracle ARM64 VM over LAN, Tailscale (&lt;25ms), or Supabase Cloud Relay.
          </Text>
        </View>
        {onCancel ? (
          <Pressable onPress={onCancel} style={[styles.cancelBtn, { borderColor: theme.line }]}>
            <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Close</Text>
          </Pressable>
        ) : null}
      </View>

      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.muted }]}>
          Paste QR / Pairing Link (`taskmaster://pair#...` or `http://100.x.y.z:8737/pair#code=...`)
        </Text>
        <TextInput
          value={pasteInput}
          onChangeText={applyLink}
          placeholder="Paste pairing link or Oracle VM JSON payload"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          multiline
          style={[styles.input, styles.multiline, { color: theme.ink, borderColor: theme.line }]}
        />
      </View>

      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.muted }]}>Machine Name & Role</Text>
        <TextInput
          value={name}
          onChangeText={setName}
          placeholder="e.g. Oracle ARM64 VM or ThinkPad"
          placeholderTextColor={theme.muted}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <View style={styles.roleRow}>
          {(["oracle-vm", "laptop", "workstation"] as MachineRole[]).map((r) => {
            const selected = role === r;
            return (
              <Pressable
                key={r}
                onPress={() => setRole(r)}
                style={[
                  styles.roleChip,
                  {
                    borderColor: selected ? theme.ink : theme.line,
                    backgroundColor: selected ? theme.accentBg : theme.surfaceElevated,
                  },
                ]}
              >
                <Text
                  style={{
                    color: selected ? theme.accentInk : theme.ink,
                    fontSize: 12,
                    fontWeight: "600",
                  }}
                >
                  {r === "oracle-vm" ? "Oracle VM" : r === "laptop" ? "Laptop" : "Workstation"}
                </Text>
              </Pressable>
            );
          })}
        </View>
      </View>

      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.muted }]}>Tier 1 · Direct LAN / Tailscale</Text>
        <TextInput
          value={tailscaleUrl}
          onChangeText={setTailscaleUrl}
          placeholder="Tailscale URL (e.g. http://100.80.12.4:8737)"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={directUrl}
          onChangeText={setDirectUrl}
          placeholder="LAN URL (e.g. http://192.168.1.42:8737)"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={code}
          onChangeText={setCode}
          placeholder="One-time pairing code (or leave blank if token set)"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={token}
          onChangeText={setToken}
          placeholder="Existing bearer token (optional)"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          secureTextEntry
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
      </View>

      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.muted }]}>
          Tier 2/3 · Supabase Cloud Relay (Optional Fallback)
        </Text>
        <TextInput
          value={supabaseUrl}
          onChangeText={setSupabaseUrl}
          placeholder="https://<ref>.supabase.co"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={supabaseMachineId}
          onChangeText={setSupabaseMachineId}
          placeholder="Machine ID"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={supabaseAnonKey}
          onChangeText={setSupabaseAnonKey}
          placeholder="Supabase anon key"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          secureTextEntry
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={supabasePhoneToken}
          onChangeText={setSupabasePhoneToken}
          placeholder="Phone relay JWT (optional)"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          secureTextEntry
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
      </View>

      {error ? (
        <View style={[styles.errorBox, { borderColor: theme.statusFailed }]}>
          <Text style={{ color: theme.statusFailed, fontSize: 13 }}>{error}</Text>
        </View>
      ) : null}

      <Pressable
        disabled={busy}
        onPress={handleConnect}
        style={[styles.primaryBtn, { backgroundColor: theme.accentBg, opacity: busy ? 0.6 : 1 }]}
      >
        {busy ? (
          <ActivityIndicator color={theme.accentInk} />
        ) : (
          <Text style={[styles.primaryBtnText, { color: theme.accentInk }]}>Connect Machine</Text>
        )}
      </Pressable>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 16, gap: 14, paddingBottom: 36 },
  headerRow: { flexDirection: "row", alignItems: "flex-start", gap: 12 },
  title: { fontSize: 22, fontWeight: "700" },
  subtitle: { fontSize: 13, lineHeight: 18, marginTop: 4 },
  cancelBtn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 12, paddingVertical: 6 },
  section: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 10 },
  label: { fontSize: 11, fontWeight: "600", textTransform: "uppercase", letterSpacing: 0.4 },
  input: {
    borderWidth: 1,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 9,
    fontSize: 13,
  },
  multiline: { minHeight: 62, textAlignVertical: "top" },
  roleRow: { flexDirection: "row", gap: 8 },
  roleChip: { flex: 1, borderWidth: 1, borderRadius: 8, paddingVertical: 8, alignItems: "center" },
  errorBox: { borderWidth: 1, borderRadius: 10, padding: 10 },
  primaryBtn: { borderRadius: 10, paddingVertical: 13, alignItems: "center" },
  primaryBtnText: { fontSize: 14, fontWeight: "700" },
});
