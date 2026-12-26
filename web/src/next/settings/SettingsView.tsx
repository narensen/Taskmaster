import { lazy, Suspense } from "react";

export type { SettingsSectionId } from "./SettingsPage";

const SettingsPage = lazy(() => import("./SettingsPage").then((m) => ({ default: m.SettingsPage })));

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
