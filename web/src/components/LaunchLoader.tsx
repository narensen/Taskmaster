/** Monochrome Suspense loading state for the old screens. */

/** A whole page that is still on its way: a shared run, or the first connection. */
export function BootScreenLoader({ label }: { label: string }) {
  return (
    <div className="tm-boot" role="status" aria-live="polite">
      <div className="tm-boot-sub">{label}</div>
    </div>
  );
}

/** Route-level Suspense fallback inside the main shell so navigation never flashes blank. */
export function RouteLoader({ label = "Loading view…" }: { label?: string }) {
  return (
    <div className="page tm-route-loader" aria-busy="true" role="status" aria-live="polite" data-testid="route-loader">
      <div className="tm-route-loader-head">
        <span className="skeleton tm-route-skel-title" aria-hidden="true" />
        <span className="skeleton tm-route-skel-sub" aria-hidden="true" />
      </div>
      <div className="tm-route-loader-center">
        <div className="tm-boot-sub">{label}</div>
      </div>
      <div className="tm-route-loader-cards" aria-hidden="true">
        <span className="skeleton tall" />
        <span className="skeleton tall" />
      </div>
    </div>
  );
}
