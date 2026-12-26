import { lazy, Suspense } from "react";

const PromisesPage = lazy(() => import("./PromisesPage").then((m) => ({ default: m.PromisesPage })));

export function PromisesView({
  focusRoutineId,
  onMobileBack,
}: {
  focusRoutineId: string | null;
  onMobileBack: () => void;
}) {
  return (
    <Suspense fallback={<section className="tm-page" aria-busy="true" />}>
      <PromisesPage focusRoutineId={focusRoutineId} onMobileBack={onMobileBack} />
    </Suspense>
  );
}
