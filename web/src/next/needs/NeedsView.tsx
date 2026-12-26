import { lazy, Suspense } from "react";

const NeedsPage = lazy(() => import("./NeedsPage").then((m) => ({ default: m.NeedsPage })));

export function NeedsView({ onMobileBack }: { onMobileBack: () => void }) {
  return (
    <Suspense fallback={<section className="tm-page" aria-busy="true" />}>
      <NeedsPage onMobileBack={onMobileBack} />
    </Suspense>
  );
}
