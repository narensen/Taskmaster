/** Monochrome pre-paint and Suspense loading states matching the pitch-black studio chrome. */

function BootEmblem() {
  return (
    <div className="tm-boot-orb" aria-hidden="true">
      <span className="tm-boot-ring" />
      <svg className="tm-boot-mark" viewBox="0 0 32 32" width="26" height="26" fill="none">
        <rect x="3" y="3" width="26" height="26" rx="7" stroke="currentColor" strokeOpacity="0.24" strokeWidth="1.25" />
        <path d="M9.5 11.25H22.5M16 11.25V21.75" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" />
        <circle cx="21.5" cy="20.5" r="1.75" fill="currentColor" fillOpacity="0.72" />
      </svg>
    </div>
  );
}

/** Full-screen monochrome launch state shown while lazy auth/share views hydrate. */
export function BootScreenLoader({ label = "Starting workspace…" }: { label?: string }) {
  return (
    <div className="tm-boot" role="status" aria-live="polite" aria-label={label} data-testid="launch-loader">
      <div className="tm-boot-stage">
        <BootEmblem />
        <div className="tm-boot-wordmark">TASKMASTER</div>
        <div className="tm-boot-bar" aria-hidden="true">
          <span className="tm-boot-sweep" />
        </div>
        <div className="tm-boot-sub">{label}</div>
      </div>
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
        <BootEmblem />
        <div className="tm-boot-bar" aria-hidden="true">
          <span className="tm-boot-sweep" />
        </div>
        <div className="tm-boot-sub">{label}</div>
      </div>
      <div className="tm-route-loader-cards" aria-hidden="true">
        <span className="skeleton tall" />
        <span className="skeleton tall" />
      </div>
    </div>
  );
}
