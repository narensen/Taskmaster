import React, { createContext, useContext, useEffect } from "react";
import {
  ActivityIndicator, BackHandler, Platform, Pressable as NativePressable, StyleSheet,
  Text as NativeText, TextInput as NativeInput, View,
  type PressableProps, type TextInputProps, type TextProps,
} from "react-native";
import { useFonts } from "expo-font";
import { Geist_400Regular, Geist_600SemiBold } from "@expo-google-fonts/geist";
import { UbuntuMono_400Regular } from "@expo-google-fonts/ubuntu-mono";
import type { ThemePalette } from "../theme";

const FontContext = createContext(false);

export function Typography({ children }: { children: React.ReactNode }) {
  const [loaded] = useFonts({ Geist_400Regular, Geist_600SemiBold, UbuntuMono_400Regular });
  return <FontContext.Provider value={loaded}>{children}</FontContext.Provider>;
}

export function Text({ style, ...props }: TextProps) {
  const loaded = useContext(FontContext);
  const { fontWeight, fontFamily } = StyleSheet.flatten(style) ?? {};
  const mono = fontFamily === "monospace";
  const family = mono ? "UbuntuMono_400Regular"
    : Number(fontWeight) >= 500 || fontWeight === "bold" ? "Geist_600SemiBold" : "Geist_400Regular";
  return <NativeText {...props} style={[style, loaded
    ? { fontFamily: family, fontWeight: "normal" }
    : mono && Platform.OS === "ios" && { fontFamily: "Menlo" }]} />;
}

export function TextInput({ style, ...props }: TextInputProps) {
  const loaded = useContext(FontContext);
  return <NativeInput {...props} style={[ui.input, loaded && { fontFamily: "Geist_400Regular" }, style]} />;
}

export function Pressable({ style, disabled, ...props }: PressableProps) {
  return (
    <NativePressable
      accessibilityRole="button"
      disabled={disabled}
      {...props}
      accessibilityState={{ ...props.accessibilityState, disabled: disabled ?? props.accessibilityState?.disabled }}
      style={(state) => [
        ui.touch, typeof style === "function" ? style(state) : style,
        disabled && { opacity: 0.45 },
        !disabled && state.pressed && { opacity: 0.62 },
      ]}
    />
  );
}

export function Action({ theme, label, glyph, primary, selected, ...props }: PressableProps & {
  theme: ThemePalette;
  label: string;
  glyph?: string;
  primary?: boolean;
  selected?: boolean;
}) {
  return (
    <Pressable
      accessibilityLabel={label}
      accessibilityState={{ selected }}
      {...props}
      style={[ui.action, glyph ? ui.glyph : primary && [ui.primary, { backgroundColor: theme.accentBg }]]}
    >
      <Text style={{
        fontSize: glyph ? 23 : 15, fontWeight: "600", textAlign: "center", flexShrink: 1,
        color: primary && !glyph ? theme.accentInk : selected === false ? theme.muted : theme.ink,
      }}>{glyph ?? label}</Text>
    </Pressable>
  );
}

export function Notice({ theme, title, detail, loading, error, action, onPress }: {
  theme: ThemePalette;
  title: string;
  detail?: string | null;
  loading?: boolean;
  error?: boolean;
  action?: string;
  onPress?: () => void;
}) {
  return (
    <View style={ui.notice}>
      <View style={ui.row}>
        {loading && <ActivityIndicator color={theme.ink} />}
        <Text accessibilityRole={error ? "alert" : "header"} accessibilityLiveRegion="polite"
          style={[ui.title, { color: theme.ink }]}>{title}</Text>
      </View>
      {detail ? <Text selectable style={[ui.body, { color: theme.muted }]}>{detail}</Text> : null}
      {action && onPress && <Action theme={theme} label={action} onPress={onPress} />}
    </View>
  );
}

export function useBack(enabled: boolean, onBack: () => void) {
  useEffect(() => {
    if (!enabled) return;
    const listener = BackHandler.addEventListener("hardwareBackPress", () => {
      onBack();
      return true;
    });
    return () => listener.remove();
  }, [enabled, onBack]);
}

export const ui = StyleSheet.create({
  flex: { flex: 1, minWidth: 0 },
  list: { paddingHorizontal: 18, paddingBottom: 28 },
  row: { flexDirection: "row", alignItems: "center", gap: 10 },
  actions: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 18 },
  section: { borderTopWidth: StyleSheet.hairlineWidth, paddingVertical: 14, gap: 6 },
  title: { fontSize: 17, fontWeight: "600", letterSpacing: -0.2, flexShrink: 1 },
  heading: { fontSize: 26, letterSpacing: -0.6, fontWeight: "600" },
  body: { fontSize: 16, lineHeight: 23 },
  meta: { fontSize: 14, lineHeight: 20, flexShrink: 1, fontVariant: ["tabular-nums"] },
  mono: { fontFamily: "monospace", fontSize: 15, flexShrink: 1 },
  input: { minHeight: 46, fontSize: 16, paddingHorizontal: 10, paddingVertical: 10 },
  field: { borderWidth: 1, borderRadius: 8, minWidth: 0 },
  notice: { paddingVertical: 18, gap: 6, alignItems: "flex-start" },
  touch: { minHeight: 44, minWidth: 44, justifyContent: "center" },
  action: { alignItems: "center", maxWidth: "100%", paddingVertical: 6 },
  primary: { paddingHorizontal: 16, borderRadius: 8 },
  glyph: { width: 44 },
});
