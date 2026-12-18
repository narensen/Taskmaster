// Parts that are heavy and not needed for the first screen load when first shown: the
// files panel (Shiki and the diff renderer), terminals (xterm.js) and the Lottie player.

import { lazy, Suspense, type ComponentProps } from "react";

const FilesPanelLazy = lazy(() => import("./files/FilesPanel").then((m) => ({ default: m.FilesPanel })));
const QuickTerminalLazy = lazy(() => import("./terminal/QuickTerminal").then((m) => ({ default: m.QuickTerminal })));
const TranscriptLazy = lazy(() => import("./terminal/Xterm").then((m) => ({ default: m.Transcript })));
const RunTerminalPaneLazy = lazy(() => import("./terminal/RunTerminalPane").then((m) => ({ default: m.RunTerminalPane })));
const RunActionsPanelLazy = lazy(() => import("./run/RunActionsPanel").then((m) => ({ default: m.RunActionsPanel })));
const ReviewLensLazy = lazy(() => import("./run/ReviewLens").then((m) => ({ default: m.ReviewLens })));
const LivePreviewLazy = lazy(() => import("./run/LivePreview").then((m) => ({ default: m.LivePreview })));
const MissionLensLazy = lazy(() => import("./run/MissionLens").then((m) => ({ default: m.MissionLens })));
const TelemetryLensLazy = lazy(() => import("./run/TelemetryLens").then((m) => ({ default: m.TelemetryLens })));
const RunComputerPanelLazy = lazy(() => import("./run/RunComputerPanel").then((m) => ({ default: m.RunComputerPanel })));

function Lines({ n = 6 }: { n?: number }) {
  return (
    <div className="code-skel" role="status" aria-label="Loading">
      {Array.from({ length: n }, (_, i) => (
        <span key={i} className="skeleton" style={{ width: `${40 + ((i * 29) % 45)}%` }} />
      ))}
    </div>
  );
}

export function FilesPanel(props: ComponentProps<typeof FilesPanelLazy>) {
  return (
    <Suspense fallback={<Lines n={10} />}>
      <FilesPanelLazy {...props} />
    </Suspense>
  );
}

export function QuickTerminal(props: ComponentProps<typeof QuickTerminalLazy>) {
  return (
    <Suspense fallback={null}>
      <QuickTerminalLazy {...props} />
    </Suspense>
  );
}

export function Transcript(props: ComponentProps<typeof TranscriptLazy>) {
  return (
    <Suspense fallback={<Lines />}>
      <TranscriptLazy {...props} />
    </Suspense>
  );
}

export function RunTerminalPane(props: ComponentProps<typeof RunTerminalPaneLazy>) {
  return (
    <Suspense fallback={<Lines />}>
      <RunTerminalPaneLazy {...props} />
    </Suspense>
  );
}

export function RunActionsPanel(props: ComponentProps<typeof RunActionsPanelLazy>) {
  return (
    <Suspense fallback={null}>
      <RunActionsPanelLazy {...props} />
    </Suspense>
  );
}

export function ReviewLens(props: ComponentProps<typeof ReviewLensLazy>) {
  return (
    <Suspense fallback={<Lines n={8} />}>
      <ReviewLensLazy {...props} />
    </Suspense>
  );
}

export function LivePreview(props: ComponentProps<typeof LivePreviewLazy>) {
  return (
    <Suspense fallback={null}>
      <LivePreviewLazy {...props} />
    </Suspense>
  );
}

export function MissionLens(props: ComponentProps<typeof MissionLensLazy>) {
  return (
    <Suspense fallback={<Lines n={8} />}>
      <MissionLensLazy {...props} />
    </Suspense>
  );
}

export function TelemetryLens(props: ComponentProps<typeof TelemetryLensLazy>) {
  return (
    <Suspense fallback={<Lines n={8} />}>
      <TelemetryLensLazy {...props} />
    </Suspense>
  );
}

export function RunComputerPanel(props: ComponentProps<typeof RunComputerPanelLazy>) {
  return (
    <Suspense fallback={null}>
      <RunComputerPanelLazy {...props} />
    </Suspense>
  );
}

/** Start loading the files panel early, e.g. when the pointer nears its tab. */
export function preloadFiles() {
  void import("./files/FilesPanel");
}
