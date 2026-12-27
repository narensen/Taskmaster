import React, { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Image,
  Linking,
  Platform,
  ScrollView,
  StyleSheet,
  View,
} from "react-native";
import { Pressable, Text, TextInput } from "../components/UI";
import { CameraView, useCameraPermissions } from "expo-camera";
import { scanOffer } from "../store/machineLogic";
import type { ThemePalette } from "../theme";
import type { MachineProfile, MachineRole, PhoneRoad } from "../types";
import { normalizeBaseUrl, parsePairingUri, redactPairingInput } from "../store/machines";
import { Assistant } from "./Assistant";
import { TaskmasterClient } from "../transport/client";

interface PairScreenProps {
  theme: ThemePalette;
  initialLink?: string | null;
  onPaired: (machine: MachineProfile) => void;
  onCancel?: () => void;
}

export function PairScreen({ theme, initialLink, onPaired, onCancel }: PairScreenProps) {
  const [permission, requestPermission] = useCameraPermissions();
  const [scanning, setScanning] = useState(false);
  const [manual, setManual] = useState(Boolean(initialLink));
  const claimed = useRef(false);
  const [assistant, setAssistant] = useState<"assistant">();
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
  const [relayAccount, setRelayAccount] = useState("");
  const emailRef = useRef("");
  const passwordRef = useRef("");
  const [road, setRoad] = useState<{ road: PhoneRoad; cloudId?: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!initialLink) return;
    setManual(true);
    applyLink(initialLink);
  }, [initialLink]);

  async function openScanner() {
    setError(null);
    setManual(false);
    try {
      const camera = permission?.granted ? permission : await requestPermission();
      if (!camera.granted) {
        setError("Allow camera access to scan, or use a pairing link below.");
        return;
      }
      claimed.current = false;
      setScanning(true);
    } catch {
      setError("Camera unavailable. Use a pairing link below.");
    }
  }

  async function scan(data: string) {
    // One scanner × repeated frame callbacks. Claim the first result synchronously.
    if (claimed.current) return;
    claimed.current = true;
    setScanning(false);
    const offer = scanOffer(data);
    if (!offer?.code) {
      setError("Scan a fresh pairing QR from Taskmaster on your computer.");
      return;
    }
    const base = offer.directUrl || offer.tailscaleUrl;
    if (Platform.OS === "android" && base?.startsWith("http://") &&
        !/^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?$/i.test(base)) {
      setError("Android blocks this kind of link. On your computer, open Settings → Devices, turn on Reach this computer from anywhere, then scan a new link.");
      return;
    }
    setBusy(true);
    try {
      const client = new TaskmasterClient({
        id: `m-${Date.now().toString(36)}`,
        name: offer.name || (base ? new URL(base).hostname : "Computer"),
        role: offer.role || "laptop", tier: "offline", online: false,
        directUrl: offer.directUrl, tailscaleUrl: offer.tailscaleUrl, road: offer.road, cloudId: offer.cloudId,
        supabaseUrl: offer.supabaseUrl, supabaseAnonKey: offer.supabaseAnonKey,
        supabaseMachineId: offer.supabaseMachineId,
      });
      if (offer.email && offer.password) {
        await client.pairSupabasePhone({ email: offer.email, password: offer.password, code: offer.code });
      } else {
        await client.pairWithCode(offer.code);
      }
      const paired = await client.refreshTier();
      if (offer.alternate) {
        const { url, code } = offer.alternate;
        // Paired by itself, so the cloud account never reaches this address. Then both are roads to one computer.
        const direct = new TaskmasterClient({ id: paired.id, name: paired.name,
          role: paired.role, directUrl: url, tier: "offline", online: false });
        try {
          const token = await direct.pairWithCode(code);
          onPaired(await new TaskmasterClient({ ...paired, directUrl: url, token }).refreshTier());
          return;
        } catch {
          Alert.alert("Connected through the cloud", "The direct connection didn’t answer. Everything works through the cloud, a little slower.");
        }
      }
      onPaired(paired);
    } catch {
      setError("Couldn’t pair. Check the computer is online and scan a new QR code.");
    } finally {
      setBusy(false);
    }
  }

  function applyLink(raw: string) {
    const parsed = parsePairingUri(raw);
    if (!parsed) {
      setPasteInput(raw);
      return;
    }
    if (parsed.name) setName(parsed.name);
    if (parsed.role) setRole(parsed.role);
    if (parsed.directUrl) setDirectUrl(parsed.directUrl);
    if (parsed.tailscaleUrl) setTailscaleUrl(parsed.tailscaleUrl);
    if (parsed.code) setCode(parsed.code);
    setRoad(parsed.road && { road: parsed.road, cloudId: parsed.cloudId });
    if (parsed.token) setToken(parsed.token);
    if (parsed.supabaseUrl) setSupabaseUrl(parsed.supabaseUrl);
    if (parsed.supabaseAnonKey) setSupabaseAnonKey(parsed.supabaseAnonKey);
    if (parsed.supabaseMachineId) setSupabaseMachineId(parsed.supabaseMachineId);
    if (parsed.supabasePhoneToken) setSupabasePhoneToken(parsed.supabasePhoneToken);
    emailRef.current = parsed.email ?? "";
    passwordRef.current = parsed.password ?? "";
    setRelayAccount(parsed.email ?? "");
    const hidesSecret = Boolean(parsed.password) || /[#?&]pair=/i.test(raw);
    setPasteInput(hidesSecret ? redactPairingInput(raw) : raw);
    setError(null);
  }

  function safeError(err: unknown): string {
    let message = err instanceof Error ? err.message : String(err);
    const secrets = [passwordRef.current, supabaseAnonKey, token].filter((value) => value.length > 3);
    for (const secret of secrets) message = message.split(secret).join("");
    return message.trim() || "Could not connect.";
  }

  async function handleConnect() {
    setError(null);
    const cleanDirect = directUrl.trim() ? normalizeBaseUrl(directUrl) : undefined;
    const cleanTailscale = tailscaleUrl.trim() ? normalizeBaseUrl(tailscaleUrl) : undefined;
    const hasSupabase = Boolean(
      supabaseUrl.trim() && supabaseAnonKey.trim() && supabaseMachineId.trim()
    );
    if (!cleanDirect && !cleanTailscale && !hasSupabase && !road) {
      setError("Paste a pairing link, or enter an address of your computer.");
      return;
    }

    setBusy(true);
    try {
      const draft: MachineProfile = {
        id: `m-${Date.now().toString(36)}`,
        name: name.trim() || (role === "oracle-vm" ? "Oracle VM" : role === "vmware" ? "VMware guest" : role === "workstation" ? "Workstation" : "Laptop"),
        role,
        directUrl: cleanDirect,
        tailscaleUrl: cleanTailscale,
        ...road,
        token: token.trim() || undefined,
        supabaseUrl: supabaseUrl.trim() ? normalizeBaseUrl(supabaseUrl) : undefined,
        supabaseAnonKey: supabaseAnonKey.trim() || undefined,
        supabaseMachineId: supabaseMachineId.trim() || undefined,
        supabasePhoneToken: supabasePhoneToken.trim() || undefined,
        tier: "offline",
        online: false,
      };
      const client = new TaskmasterClient(draft);
      const relayPassword = passwordRef.current;
      if (relayPassword && emailRef.current && hasSupabase) {
        await client.pairSupabasePhone({
          email: emailRef.current,
          password: relayPassword,
          code: code.trim(),
          label: "Taskmaster Mobile",
        });
        passwordRef.current = "";
      } else if (!draft.token && code.trim() && (cleanDirect || cleanTailscale || road)) {
        await client.pairWithCode(code.trim(), "Taskmaster Mobile");
      }
      const probed = await client.refreshTier();
      onPaired(probed);
    } catch (err) {
      setError(safeError(err));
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
      {assistant && <Assistant autoListen theme={theme} context={() => ""} close={() => setAssistant(undefined)} />}
      {!scanning && <View style={{ flexDirection: "row", alignItems: "center", gap: 12, marginBottom: 18 }}>
        <Image source={require("../../assets/icon.png")} style={{ width: 46, height: 46, borderRadius: 14 }} />
        <Text style={{ color: theme.ink, fontSize: 21, fontWeight: "600" }}>Taskmaster</Text>
      </View>}
      <View style={styles.headerRow}>
        <View style={{ flex: 1 }}>
          <Text style={[styles.title, { color: theme.ink }]}>Pair your computer</Text>
          <Text style={[styles.subtitle, { color: theme.muted }]}>
            Open Connect in Taskmaster on your computer and create a pairing QR code.
          </Text>
        </View>
        {onCancel ? (
          <Pressable onPress={onCancel} style={[styles.cancelBtn, { borderColor: theme.line }]}>
            <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Close</Text>
          </Pressable>
        ) : null}
      </View>

      {scanning && (
        <CameraView style={{ width: "100%", aspectRatio: 1 }} facing="back"
          barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
          onMountError={() => { setScanning(false); setError("Camera unavailable. Use a pairing link below."); }}
          onBarcodeScanned={({ data }) => void scan(data)} />
      )}
      <Pressable accessibilityRole="button" disabled={busy}
        onPress={() => scanning ? setScanning(false) : void openScanner()}
        style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}>
        <Text style={[styles.primaryBtnText, { color: theme.accentInk }]}>
          {busy ? "Pairing…" : scanning ? "Cancel scan" : "Scan QR code"}
        </Text>
      </Pressable>
      {error && !manual && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
      {permission?.canAskAgain === false && !permission.granted &&
        <Pressable onPress={() => void Linking.openSettings()}><Text style={{ color: theme.ink }}>Open camera settings</Text></Pressable>}
      {!scanning && !busy && <Pressable accessibilityRole="button" style={styles.primaryBtn}
        onPress={() => { setManual(!manual); setError(null); }}>
        <Text style={{ color: theme.ink }}>{manual ? "Hide manual setup" : "Use a link or enter details"}</Text>
      </Pressable>}
      {!manual && !scanning && !busy && !onCancel && Platform.OS === "android" && (
        <View style={{ gap: 12 }}>
        <Pressable accessibilityRole="button" style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]} onPress={() => setAssistant("assistant")}>
          <Text style={{ color: theme.ink, fontSize: 16, fontWeight: "600" }}>Start voice mode</Text>
          <Text style={{ color: theme.muted }}>Alarms, reminders and calendar without pairing</Text>
        </Pressable>
        </View>
      )}
      {manual && <>
      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.muted }]}>
          Pairing link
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
          {(["oracle-vm", "vmware", "laptop", "workstation"] as MachineRole[]).map((r) => {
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
                  {r === "oracle-vm" ? "Oracle VM" : r === "vmware" ? "VMware" : r === "laptop" ? "Laptop" : "Workstation"}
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
        {relayAccount ? (
          <Text style={{ color: theme.muted, fontSize: 12 }}>
            Phone account {relayAccount}. The link password is used to sign in and is not shown or saved.
          </Text>
        ) : null}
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
        <View style={[styles.errorBox, { borderColor: theme.ink }]}>
          <Text style={{ color: theme.ink, fontSize: 13 }}>{error}</Text>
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
      </>}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 22, paddingTop: 32, gap: 14, paddingBottom: 36 },
  headerRow: { flexDirection: "row", alignItems: "flex-start", gap: 12 },
  title: { fontSize: 28, fontWeight: "600", letterSpacing: -0.8 },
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
  roleRow: { flexWrap: "wrap", flexDirection: "row", gap: 8 },
  roleChip: { flex: 1, borderWidth: 1, borderRadius: 8, paddingVertical: 8, alignItems: "center" },
  errorBox: { borderWidth: 1, borderRadius: 10, padding: 10 },
  primaryBtn: { borderRadius: 14, minHeight: 50, justifyContent: "center", paddingVertical: 13, alignItems: "center" },
  primaryBtnText: { fontSize: 16, fontWeight: "700" },
});
