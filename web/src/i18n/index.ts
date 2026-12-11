// Lightweight 11-language localization dictionary for Taskmaster Web + RTL document alignment.

import { usePrefs } from "../prefs";

export const SUPPORTED_LOCALES = [
  { code: "en", label: "English", rtl: false },
  { code: "es", label: "Español", rtl: false },
  { code: "fr", label: "Français", rtl: false },
  { code: "de", label: "Deutsch", rtl: false },
  { code: "ja", label: "日本語", rtl: false },
  { code: "zh", label: "中文", rtl: false },
  { code: "ko", label: "한국어", rtl: false },
  { code: "pt", label: "Português", rtl: false },
  { code: "hi", label: "हिन्दी", rtl: false },
  { code: "ar", label: "العربية", rtl: true },
  { code: "ru", label: "Русский", rtl: false },
] as const;

export type LocaleCode = (typeof SUPPORTED_LOCALES)[number]["code"];

const STRINGS: Record<LocaleCode, Record<string, string>> = {
  en: { newRun: "New run", runs: "Runs", files: "Files", providers: "Providers", settings: "Settings", skills: "Skills", connect: "Connect", reviews: "Reviews", search: "Search", start: "Start run", cancel: "Cancel" },
  es: { newRun: "Nueva ejecución", runs: "Ejecuciones", files: "Archivos", providers: "Proveedores", settings: "Ajustes", skills: "Habilidades", connect: "Conectar", reviews: "Revisiones", search: "Buscar", start: "Iniciar", cancel: "Cancelar" },
  fr: { newRun: "Nouvelle tâche", runs: "Tâches", files: "Fichiers", providers: "Fournisseurs", settings: "Paramètres", skills: "Compétences", connect: "Connecter", reviews: "Revues", search: "Rechercher", start: "Démarrer", cancel: "Annuler" },
  de: { newRun: "Neuer Lauf", runs: "Läufe", files: "Dateien", providers: "Anbieter", settings: "Einstellungen", skills: "Fähigkeiten", connect: "Verbinden", reviews: "Reviews", search: "Suchen", start: "Starten", cancel: "Abbrechen" },
  ja: { newRun: "新しい実行", runs: "実行履歴", files: "ファイル", providers: "プロバイダー", settings: "設定", skills: "スキル", connect: "接続", reviews: "レビュー", search: "検索", start: "開始", cancel: "キャンセル" },
  zh: { newRun: "新建任务", runs: "任务", files: "文件", providers: "模型提供方", settings: "设置", skills: "技能", connect: "连接", reviews: "代码审查", search: "搜索", start: "启动", cancel: "取消" },
  ko: { newRun: "새 실행", runs: "실행 목록", files: "파일", providers: "공급자", settings: "설정", skills: "스킬", connect: "연결", reviews: "리뷰", search: "검색", start: "시작", cancel: "취소" },
  pt: { newRun: "Nova execução", runs: "Execuções", files: "Arquivos", providers: "Provedores", settings: "Configurações", skills: "Habilidades", connect: "Conectar", reviews: "Revisões", search: "Buscar", start: "Iniciar", cancel: "Cancelar" },
  hi: { newRun: "नया रन", runs: "रन", files: "फ़ाइलें", providers: "प्रदाता", settings: "सेटिंग्स", skills: "कौशल", connect: "कनेक्ट", reviews: "समीक्षा", search: "खोजें", start: "शुरू करें", cancel: "रद करें" },
  ar: { newRun: "تشغيل جديد", runs: "التشغيلات", files: "الملفات", providers: "المزودون", settings: "الإعدادات", skills: "المهارات", connect: "اتصال", reviews: "المراجعات", search: "بحث", start: "بدء", cancel: "إلغاء" },
  ru: { newRun: "Новый запуск", runs: "Запуски", files: "Файлы", providers: "Провайдеры", settings: "Настройки", skills: "Навыки", connect: "Подключение", reviews: "Проверки", search: "Поиск", start: "Запустить", cancel: "Отмена" },
};

export function isRtlLocale(locale: LocaleCode): boolean {
  return SUPPORTED_LOCALES.find((l) => l.code === locale)?.rtl ?? false;
}

export function applyLocaleDocument(locale: LocaleCode) {
  if (typeof document === "undefined") return;
  document.documentElement.lang = locale;
  document.documentElement.dir = isRtlLocale(locale) ? "rtl" : "ltr";
}

export function t(key: string, locale: LocaleCode = "en"): string {
  return STRINGS[locale]?.[key] ?? STRINGS.en[key] ?? key;
}

export function useI18n() {
  const p = usePrefs();
  const locale = ((p as unknown as { locale?: LocaleCode }).locale ?? "en") as LocaleCode;
  return {
    locale,
    rtl: isRtlLocale(locale),
    t: (key: string) => t(key, locale),
  };
}
