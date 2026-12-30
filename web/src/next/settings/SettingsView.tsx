import { lazy, Suspense } from "react";

export type { SettingsSectionId } from "./SettingsPage";

const loadSettingsPage = () => import("./SettingsPage");
const SettingsPage = lazy(() => loadSettingsPage().then((m) => ({ default: m.SettingsPage })));

export function preloadSettingsPage() {
  void loadSettingsPage();
}

export function SettingsView({
  section,
  onMobileBack,
}: {
  section: string | null;
  onMobileBack: () => void;
}) {
  return (
    <Suspense fallback={<section className="tm-page" aria-busy="true" />}>
      <SettingsPage section={section} onMobileBack={onMobileBack} />
    </Suspense>
  );
}
