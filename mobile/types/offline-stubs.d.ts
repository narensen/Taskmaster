// Minimal ambient declarations used ONLY by `tsconfig.typecheck.json` when checking `mobile/`
// offline without installing Expo's full `node_modules` tree. Real Expo builds use `tsconfig.json`.

declare module "react-native" {
  import type * as React from "react";

  export type ColorValue = string;
  export type StyleProp<T> = T | ReadonlyArray<StyleProp<T>> | false | null | undefined;
  export interface ViewStyle {
    [key: string]: unknown;
  }
  export interface TextStyle extends ViewStyle {
    [key: string]: unknown;
  }

  export interface NativeSyntheticEvent<T> {
    nativeEvent: T;
  }

  export interface AccessibilityProps {
    accessibilityLabel?: string;
    accessibilityHint?: string;
    accessibilityRole?: string;
    accessibilityState?: { selected?: boolean; expanded?: boolean; disabled?: boolean; checked?: boolean };
    accessibilityLiveRegion?: "polite" | "assertive" | "none";
    onAccessibilityEscape?: () => void;
  }
  export interface ViewProps extends AccessibilityProps {
    style?: StyleProp<ViewStyle>;
    children?: React.ReactNode;
    testID?: string;
  }
  export interface TextProps extends AccessibilityProps {
    style?: StyleProp<TextStyle>;
    children?: React.ReactNode;
    numberOfLines?: number;
    selectable?: boolean;
  }
  export interface ScrollViewProps extends ViewProps {
    horizontal?: boolean;
    showsHorizontalScrollIndicator?: boolean;
    contentContainerStyle?: StyleProp<ViewStyle>;
    keyboardShouldPersistTaps?: "always" | "never" | "handled";
    refreshControl?: React.ReactElement;
  }
  export interface FlatListProps<ItemT> extends ViewProps {
    keyboardShouldPersistTaps?: "always" | "never" | "handled";
    data: ReadonlyArray<ItemT> | null | undefined;
    renderItem: (info: { item: ItemT; index: number }) => React.ReactElement | null;
    keyExtractor?: (item: ItemT, index: number) => string;
    ListEmptyComponent?: React.ReactElement | null;
    ListHeaderComponent?: React.ReactElement | null;
    contentContainerStyle?: StyleProp<ViewStyle>;
    refreshControl?: React.ReactElement;
  }
  export interface PressableProps extends Omit<ViewProps, "style"> {
    style?: StyleProp<ViewStyle> | ((state: { pressed: boolean }) => StyleProp<ViewStyle>);
    onPress?: () => void;
    onPressIn?: () => void;
    onPressOut?: () => void;
    onLongPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    accessibilityRole?: string;
  }
  export interface TextInputProps extends AccessibilityProps {
    value?: string;
    onChangeText?: (text: string) => void;
    placeholder?: string;
    placeholderTextColor?: ColorValue;
    style?: StyleProp<TextStyle>;
    multiline?: boolean;
    numberOfLines?: number;
    autoCapitalize?: "none" | "sentences" | "words" | "characters";
    autoCorrect?: boolean;
    secureTextEntry?: boolean;
    returnKeyType?: "done" | "go" | "next" | "search" | "send";
    onSubmitEditing?: () => void;
    editable?: boolean;
  }
  export interface SwitchProps extends AccessibilityProps {
    value?: boolean;
    onValueChange?: (value: boolean) => void;
    trackColor?: { false?: ColorValue; true?: ColorValue };
    thumbColor?: ColorValue;
  }
  export interface RefreshControlProps {
    refreshing: boolean;
    onRefresh?: () => void;
    tintColor?: ColorValue;
  }
  export interface ActivityIndicatorProps {
    size?: "small" | "large" | number;
    color?: ColorValue;
  }
  export interface KeyboardAvoidingViewProps extends ViewProps {
    behavior?: "height" | "position" | "padding";
  }

  export const View: React.ComponentType<ViewProps>;
  export const SafeAreaView: React.ComponentType<ViewProps>;
  export const Text: React.ComponentType<TextProps>;
  export const ScrollView: React.ComponentType<ScrollViewProps>;
  export class FlatList<ItemT = unknown> extends React.Component<FlatListProps<ItemT>> {}
  export const Pressable: React.ComponentType<PressableProps>;
  export const TextInput: React.ComponentType<TextInputProps>;
  export const Switch: React.ComponentType<SwitchProps>;
  export const RefreshControl: React.ComponentType<RefreshControlProps>;
  export const ActivityIndicator: React.ComponentType<ActivityIndicatorProps>;
  export const KeyboardAvoidingView: React.ComponentType<KeyboardAvoidingViewProps>;

  export const StyleSheet: {
    create<T extends Record<string, ViewStyle | TextStyle>>(styles: T): T;
    flatten(style: StyleProp<TextStyle>): TextStyle;
    hairlineWidth: number;
  };
  export const Platform: {
    OS: "ios" | "android" | "web" | "windows" | "macos";
    select<T>(specifics: Partial<Record<"ios" | "android" | "web" | "default", T>>): T | undefined;
  };
  export function useColorScheme(): "light" | "dark" | null | undefined;
  export const Modal: React.ComponentType<ViewProps & { visible: boolean; onRequestClose: () => void }>;
  export const BackHandler: {
    addEventListener(type: "hardwareBackPress", listener: () => boolean): { remove(): void };
  };
  export const AppState: {
    currentState: string;
    addEventListener(
      type: "change",
      listener: (nextAppState: string) => void
    ): { remove(): void };
  };
  export const Alert: {
    alert(title: string, message?: string, buttons?: Array<{ text: string; onPress?: () => void; style?: string }>): void;
  };
}

declare module "expo-status-bar" {
  import type * as React from "react";
  export const StatusBar: React.ComponentType<{ style?: "auto" | "inverted" | "light" | "dark" }>;
}

declare module "expo-linking" {
  export function getInitialURL(): Promise<string | null>;
  export function addEventListener(
    type: "url",
    handler: (event: { url: string }) => void
  ): { remove(): void };
  export function openURL(url: string): Promise<boolean>;
}

declare module "expo-notifications" {
  export interface NotificationAction {
    identifier: string;
    buttonTitle: string;
    options?: {
      opensAppToForeground?: boolean;
      isDestructive?: boolean;
      isAuthenticationRequired?: boolean;
    };
  }
  export interface NotificationResponse {
    actionIdentifier: string;
    userText?: string;
    notification: {
      request: {
        identifier: string;
        content: {
          data?: Record<string, unknown>;
        };
      };
    };
  }
  export const DEFAULT_ACTION_IDENTIFIER: string;
  export function setNotificationHandler(handler: {
    handleNotification: () => Promise<{
      shouldShowBanner: boolean;
      shouldShowList: boolean;
      shouldPlaySound: boolean;
      shouldSetBadge: boolean;
    }>;
  }): void;
  export function getPermissionsAsync(): Promise<{ status: string }>;
  export function requestPermissionsAsync(): Promise<{ status: string }>;
  export function setNotificationCategoryAsync(
    identifier: string,
    actions: NotificationAction[]
  ): Promise<unknown>;
  export function scheduleNotificationAsync(request: {
    identifier?: string;
    content: {
      title: string;
      body: string;
      categoryIdentifier?: string;
      data?: Record<string, unknown>;
      sticky?: boolean;
      autoDismiss?: boolean;
      sound?: boolean | string;
    };
    trigger: null | { seconds: number };
  }): Promise<string>;
  export function dismissNotificationAsync(identifier: string): Promise<void>;
  export function addNotificationResponseReceivedListener(
    listener: (response: NotificationResponse) => void
  ): { remove(): void };
}

declare module "expo-av" {
  export const Audio: {
    requestPermissionsAsync(): Promise<{ granted: boolean }>;
    setAudioModeAsync(mode: {
      allowsRecordingIOS?: boolean;
      playsInSilentModeIOS?: boolean;
    }): Promise<void>;
    RecordingOptionsPresets: {
      HIGH_QUALITY: unknown;
    };
    Recording: {
      createAsync(options: unknown): Promise<{
        recording: {
          stopAndUnloadAsync(): Promise<unknown>;
          getURI(): string | null;
        };
      }>;
    };
    Sound: {
      createAsync(
        source: { uri: string },
        initialStatus?: { shouldPlay?: boolean }
      ): Promise<{
        sound: {
          stopAsync(): Promise<void>;
          unloadAsync(): Promise<void>;
          setOnPlaybackStatusUpdate(cb: (status: { didJustFinish?: boolean }) => void): void;
        };
      }>;
    };
  };
}

declare module "expo-modules-core" {
  export function requireOptionalNativeModule<T = unknown>(moduleName: string): T | null;
}

declare module "expo-haptics" {
  export const ImpactFeedbackStyle: { Light: string; Medium: string; Heavy: string };
  export const NotificationFeedbackType: { Success: string; Warning: string; Error: string };
  export function impactAsync(style?: string): Promise<void>;
  export function notificationAsync(type?: string): Promise<void>;
}

declare module "@react-native-async-storage/async-storage" {
  const AsyncStorage: {
    getItem(key: string): Promise<string | null>;
    setItem(key: string, value: string): Promise<void>;
    removeItem(key: string): Promise<void>;
  };
  export default AsyncStorage;
}

declare module "expo/fetch" {
  export function fetch(url: string, init: { headers: Record<string, string>; signal: AbortSignal }): Promise<Response>;
}

declare module "react-native-webview" {
  import type * as React from "react";
  export interface WebViewMessageEvent {
    nativeEvent: { data: string };
  }
  export interface WebViewProps {
    source: { uri: string; headers?: Record<string, string> } | { html: string };
    style?: unknown;
    injectedJavaScript?: string;
    onMessage?: (event: WebViewMessageEvent) => void;
    onLoadEnd?: () => void;
    allowsInlineMediaPlayback?: boolean;
    javaScriptEnabled?: boolean;
    domStorageEnabled?: boolean;
  }
  export class WebView extends React.Component<WebViewProps> {
    injectJavaScript(script: string): void;
    reload(): void;
  }
}

declare module "expo-font" {
  export function useFonts(fonts: Record<string, number>): [boolean, Error | null];
}
declare module "@expo-google-fonts/geist" {
  export const Geist_400Regular: number;
  export const Geist_600SemiBold: number;
}
declare module "@expo-google-fonts/ubuntu-mono" {
  export const UbuntuMono_400Regular: number;
}
declare module "react-native-safe-area-context" {
  import type * as React from "react";
  import type { ViewProps } from "react-native";
  export const SafeAreaProvider: React.ComponentType<ViewProps>;
  export const SafeAreaView: React.ComponentType<ViewProps>;
}
