import React, { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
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
import { PairScene } from "../components/Scene";
import { Assistant } from "./Assistant";
import { TaskmasterClient } from "../transport/client";
import { DEMO } from "../transport/demo";
import { PLAY } from "../play";
import { PrivacyScreen } from "./PrivacyScreen";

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
  const [byHand, setByHand] = useState(false);
  const claimed = useRef(false);
  const [assistant, setAssistant] = useState<"assistant">();
  const [privacy, setPrivacy] = useState(false);
  const [pasteInput, setPasteInput] = useState(initialLink ?? "");
  const [name, setName] = useState("My computer");
  const [role, setRole] = useState<MachineRole>("laptop");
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

  const linked = Boolean(road || supabaseMachineId || directUrl || tailscaleUrl);
  const voice = assistant && <Assistant autoListen theme={theme} context={() => ""} close={() => setAssistant(undefined)} />;
  return (
    // Its own frame, so the voice screen on top gets shorter with it when the keyboard opens.
    <View style={{ flex: 1 }}>
    <ScrollView
      style={{ flex: 1, backgroundColor: theme.bg }}
      contentContainerStyle={styles.container}
      keyboardShouldPersistTaps="handled"
    >
      {scanning ? (
        <View style={styles.camera}>
          <CameraView style={StyleSheet.absoluteFill} facing="back"
            barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
            onMountError={() => { setScanning(false); setError("Camera unavailable. Use a pairing link below."); }}
            onBarcodeScanned={({ data }) => void scan(data)} />
          <View pointerEvents="none" style={styles.finder} />
        </View>
      ) : <PairScene theme={theme} />}
      <View style={styles.headerRow}>
        <Text accessibilityRole="header" style={[styles.title, { color: theme.ink }]}>
          {scanning ? "Point at the QR code" : onCancel ? "Pair another computer" : "Your bots, on your phone"}
        </Text>
        {onCancel ? (
          <Pressable onPress={onCancel} style={[styles.pill, { backgroundColor: theme.surfaceElevated }]}>
            <Text style={{ color: theme.ink, fontSize: 15, fontWeight: "600" }}>Close</Text>
          </Pressable>
        ) : null}
      </View>

      {!scanning && !manual && ["Open Taskmaster on your computer.", "Go to Settings, then Devices, and create a pairing QR code.", "Scan it here."].map((step, i) => (
        <View key={step} style={styles.step}>
          <View style={[styles.number, { backgroundColor: theme.accentSoft }]}>
            <Text style={{ color: theme.ink, fontSize: 16, fontWeight: "700" }}>{i + 1}</Text>
          </View>
          <Text style={{ flex: 1, color: theme.ink, fontSize: 16, lineHeight: 23 }}>{step}</Text>
        </View>
      ))}

      <Pressable accessibilityRole="button" disabled={busy}
        onPress={() => scanning ? setScanning(false) : void openScanner()}
        style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}>
        <Text style={[styles.primaryBtnText, { color: theme.accentInk }]}>
          {busy ? "Pairing…" : scanning ? "Cancel scan" : "Scan QR code"}
        </Text>
      </Pressable>
      {error && !manual && <Text accessibilityRole="alert" style={[styles.error, { color: theme.danger }]}>{error}</Text>}
      {permission?.canAskAgain === false && !permission.granted &&
        <Pressable onPress={() => void Linking.openSettings()}><Text style={[styles.quiet, { color: theme.accent }]}>Open camera settings</Text></Pressable>}
      {!scanning && !busy && <Pressable accessibilityRole="button"
        onPress={() => { setManual(!manual); setError(null); }}>
        <Text style={[styles.quiet, { color: theme.accent }]}>{manual ? "Hide the link" : "Use a pairing link instead"}</Text>
      </Pressable>}
      {!manual && !scanning && !busy && !onCancel && Platform.OS === "android" && (
        <Pressable accessibilityRole="button" style={[styles.section, { backgroundColor: theme.surface }]} onPress={() => setAssistant("assistant")}>
          <Text style={{ color: theme.ink, fontSize: 17, fontWeight: "600" }}>Start voice mode</Text>
          <Text style={{ color: theme.muted, fontSize: 15 }}>{PLAY ? "Alarms and reminders without pairing" : "Alarms, reminders and calendar without pairing"}</Text>
        </Pressable>
      )}
      {!manual && !scanning && !busy && !onCancel && (
        <Pressable accessibilityRole="button" style={[styles.section, { backgroundColor: theme.surface }]} onPress={() => onPaired(DEMO)}>
          <Text style={{ color: theme.ink, fontSize: 17, fontWeight: "600" }}>Look around first</Text>
          <Text style={{ color: theme.muted, fontSize: 15 }}>Sample bots and chats, no computer needed</Text>
        </Pressable>
      )}
      {manual && <>
      <View style={[styles.section, { backgroundColor: theme.surface }]}>
        <Text style={[styles.label, { color: theme.ink }]}>Pairing link</Text>
        <TextInput
          value={pasteInput}
          onChangeText={applyLink}
          placeholder="Paste it here"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          multiline
          style={[styles.input, styles.multiline, { color: theme.ink, borderColor: theme.line }]}
        />
        {linked && !byHand && <Text accessibilityLiveRegion="polite" style={{ color: theme.muted, fontSize: 15 }}>This link is for {name}.</Text>}
      </View>
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: byHand }} onPress={() => setByHand(!byHand)}>
        <Text style={[styles.quiet, { color: theme.accent }]}>{byHand ? "Hide the details" : "Enter the details by hand"}</Text>
      </Pressable>
      {byHand && <>
      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.ink }]}>Name</Text>
        <TextInput
          value={name}
          onChangeText={setName}
          placeholder="My laptop"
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
                    borderColor: selected ? theme.accent : theme.line,
                    backgroundColor: selected ? theme.accentBg : theme.surfaceElevated,
                  },
                ]}
              >
                <Text
                  style={{
                    color: selected ? theme.accentInk : theme.ink,
                    fontSize: 14,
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
        <Text style={[styles.label, { color: theme.ink }]}>Address</Text>
        <TextInput
          value={tailscaleUrl}
          onChangeText={setTailscaleUrl}
          placeholder="Tailscale address, http://100.80.12.4:8737"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={directUrl}
          onChangeText={setDirectUrl}
          placeholder="Address at home, http://192.168.1.42:8737"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={code}
          onChangeText={setCode}
          placeholder="Pairing code"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
        <TextInput
          value={token}
          onChangeText={setToken}
          placeholder="Token, if you have one"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          secureTextEntry
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
      </View>

      <View style={[styles.section, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={[styles.label, { color: theme.ink }]}>
          Cloud, if you use it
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
          placeholder="Phone token, if you have one"
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          secureTextEntry
          style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
        />
      </View>

      </>}
      {error ? <Text accessibilityRole="alert" style={[styles.error, { color: theme.danger }]}>{error}</Text> : null}
      <Pressable
        disabled={busy || !linked}
        onPress={handleConnect}
        style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
      >
        {busy ? (
          <ActivityIndicator color={theme.accentInk} />
        ) : (
          <Text style={[styles.primaryBtnText, { color: theme.accentInk }]}>Connect</Text>
        )}
      </Pressable>
      </>}
      {!scanning && <Pressable accessibilityRole="button" onPress={() => setPrivacy(true)}>
        <Text style={{ color: theme.muted, fontSize: 15, textAlign: "center", paddingVertical: 8 }}>Privacy</Text>
      </Pressable>}
      {privacy && <PrivacyScreen theme={theme} close={() => setPrivacy(false)} />}
    </ScrollView>
    {voice}
    </View>
  );
}

const styles = StyleSheet.create({
  container: { width: "100%", maxWidth: 560, alignSelf: "center", padding: 18, gap: 14, paddingBottom: 40 },
  camera: { width: "100%", aspectRatio: 1, borderRadius: 30, overflow: "hidden", backgroundColor: "#000000" },
  finder: { position: "absolute", left: "18%", right: "18%", top: "18%", bottom: "18%", borderRadius: 28, borderWidth: 4, borderColor: "#FFFFFF" },
  headerRow: { flexDirection: "row", alignItems: "center", gap: 12, marginTop: 6, marginBottom: 2 },
  title: { flex: 1, fontSize: 28, lineHeight: 33, fontWeight: "700", letterSpacing: -0.6 },
  pill: { minHeight: 44, borderRadius: 22, paddingHorizontal: 18 },
  step: { flexDirection: "row", alignItems: "center", gap: 14 },
  number: { width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center" },
  section: { borderRadius: 24, padding: 16, gap: 10 },
  label: { fontSize: 15, fontWeight: "600" },
  input: { borderWidth: 1, borderRadius: 16, paddingHorizontal: 14, paddingVertical: 11, fontSize: 16 },
  multiline: { minHeight: 76, textAlignVertical: "top" },
  roleRow: { flexWrap: "wrap", flexDirection: "row", gap: 8 },
  roleChip: { borderWidth: 1, borderRadius: 20, paddingHorizontal: 14, paddingVertical: 8, alignItems: "center" },
  error: { fontSize: 15, lineHeight: 21 },
  quiet: { fontSize: 16, fontWeight: "600", textAlign: "center" },
  primaryBtn: { borderRadius: 28, minHeight: 56, justifyContent: "center", paddingVertical: 13, alignItems: "center", marginTop: 4 },
  primaryBtnText: { fontSize: 17, fontWeight: "700" },
});
