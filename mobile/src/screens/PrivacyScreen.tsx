import React from "react";
import { Modal, ScrollView, View } from "react-native";
import { SafeAreaProvider, SafeAreaView } from "react-native-safe-area-context";
import { Action, Text, ui } from "../components/UI";
import { CONTACT, PLAY, TO_THE_EDGE } from "../play";
import { policy } from "../privacy";
import type { ThemePalette } from "../theme";

export function PrivacyScreen({ theme, close }: { theme: ThemePalette; close: () => void }) {
  return (
    <Modal {...TO_THE_EDGE} visible animationType="slide" onRequestClose={close}>
      <SafeAreaProvider>
        <SafeAreaView style={[ui.flex, { backgroundColor: theme.bg }]} onAccessibilityEscape={close}>
          <View style={[ui.row, { justifyContent: "space-between", paddingLeft: 20, paddingRight: 6, paddingVertical: 6 }]}>
            <Text accessibilityRole="header" style={[ui.heading, ui.flex, { color: theme.ink }]}>Privacy</Text>
            <Action theme={theme} label="Close privacy" glyph="×" onPress={close} />
          </View>
          <ScrollView contentContainerStyle={{ paddingHorizontal: 20, paddingBottom: 32, gap: 20 }}>
            {policy(CONTACT, PLAY).map(({ title, text }) => (
              <View key={title} style={{ gap: 6 }}>
                <Text accessibilityRole="header" style={{ color: theme.ink, fontSize: 18, fontWeight: "700" }}>{title}</Text>
                {text.map((line) => <Text key={line} selectable style={{ color: theme.ink, fontSize: 16, lineHeight: 24 }}>{line}</Text>)}
              </View>
            ))}
          </ScrollView>
        </SafeAreaView>
      </SafeAreaProvider>
    </Modal>
  );
}
