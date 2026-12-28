import React from "react";
import { Image, StyleSheet, View } from "react-native";
import type { ThemePalette } from "../theme";

/** Every computer keeps its own colour. */
const HUES = ["#F2703A", "#2F9BE0", "#8A5CF0", "#27B07A", "#E8599B", "#D79A1C"] as const;
export function hueOf(id: string): string {
  let n = 7;
  for (const c of id) n = (n * 31 + c.charCodeAt(0)) % 3600;
  return HUES[n % HUES.length]!;
}

/** A laptop, drawn with plain shapes. */
export function Laptop({ size, colour, awake = true }: { size: number; colour: string; awake?: boolean }) {
  return (
    <View style={{ width: size, alignItems: "center" }} accessible={false} importantForAccessibility="no-hide-descendants">
      <View style={{ width: size * 0.78, height: size * 0.52, borderRadius: size * 0.08, padding: size * 0.05, backgroundColor: "#2B2740" }}>
        <View style={{ flex: 1, borderRadius: size * 0.04, overflow: "hidden", backgroundColor: awake ? colour : "#77708A" }}>
          {awake && <View style={{ position: "absolute", left: -size * 0.1, top: -size * 0.2, width: size * 0.3, height: size, backgroundColor: "#FFFFFF", opacity: 0.25, transform: [{ rotate: "28deg" }] }} />}
        </View>
      </View>
      <View style={{ width: size, height: size * 0.07, borderBottomLeftRadius: size * 0.05, borderBottomRightRadius: size * 0.05, backgroundColor: "#CFC8DB" }} />
    </View>
  );
}

/** This phone and the computer, with the road between them. */
export function PairScene({ theme }: { theme: ThemePalette }) {
  const night = theme.mode === "dark";
  return (
    <View style={[styles.sky, { backgroundColor: theme.sky }]} accessible={false} importantForAccessibility="no-hide-descendants">
      <View style={[styles.sun, { backgroundColor: night ? "#F8DFA6" : "#FFF1C2" }]} />
      <View style={[styles.hill, { left: "-22%", bottom: -170, backgroundColor: theme.hillFar }]} />
      <View style={[styles.hill, { right: "-26%", bottom: -188, backgroundColor: theme.hill }]} />
      {[0, 1, 2, 3, 4, 5, 6].map((i) => (
        <View key={i} style={[styles.dot, { left: `${34 + i * 4.6}%`, bottom: 82 + 22 * Math.sin((Math.PI * (i + 0.5)) / 7), backgroundColor: night ? "#FFFFFF" : theme.accent }]} />
      ))}
      <View style={styles.phone}>
        <Image source={require("../../assets/icon.png")} style={{ width: 42, height: 42, borderRadius: 12 }} />
      </View>
      <View style={styles.laptop}><Laptop size={124} colour={HUES[1]} /></View>
    </View>
  );
}

const styles = StyleSheet.create({
  sky: { height: 212, borderRadius: 30, overflow: "hidden" },
  sun: { position: "absolute", right: 44, top: 24, width: 46, height: 46, borderRadius: 23 },
  hill: { position: "absolute", width: "84%", height: 240, borderRadius: 240 },
  dot: { position: "absolute", width: 7, height: 7, borderRadius: 4 },
  phone: { position: "absolute", left: "12%", bottom: 26, width: 62, height: 112, borderRadius: 16, borderWidth: 4, borderColor: "#2B2740", backgroundColor: "#FFB899", alignItems: "center", justifyContent: "center" },
  laptop: { position: "absolute", right: "7%", bottom: 26 },
});
