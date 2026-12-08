Stack: React 19 + TypeScript + Vite 6. No extra packages are pre-installed unless added by a contract setup step.

Shared state, API clients, and components belong in contract files under `src/lib/` or `src/components/`. Pages or feature panels live under `src/features/<id>/` and must not import directly from another feature folder. `src/main.tsx` and `src/styles.css` are shared and already exist; wire new routes or panels in `src/App.tsx` cleanly.
