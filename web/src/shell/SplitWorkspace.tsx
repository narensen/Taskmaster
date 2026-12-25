import type { ReactNode } from "react";
import { Group as PanelGroup, Panel, Separator } from "react-resizable-panels";
import { X } from "lucide-react";
import { navigate } from "../router";

import type { RunSummary } from "../api";

export function SplitWorkspace({
  path,
  splitPath,
  setSplitPath,
  runs,
  renderPage,
}: {
  path: string;
  splitPath: string;
  setSplitPath: (next: string | null) => void;
  runs: RunSummary[];
  renderPage: (targetPath: string) => ReactNode;
}) {
  return (
    <div className="ws-split-wrap" data-testid="workspace-split">
      <PanelGroup orientation="horizontal" id="taskmaster-workspace-split">
        <Panel id="ws-primary" defaultSize="55%" minSize="30%">
          <div key={path} className="route ws-pane-scroll">
            {renderPage(path)}
          </div>
        </Panel>
        <Separator className="split-handle" />
        <Panel id="ws-secondary" defaultSize="45%" minSize="25%">
          <div className="ws-secondary-pane">
            <div className="ws-secondary-bar">
              <select
                className="ws-secondary-select"
                aria-label="Split pane view"
                value={splitPath}
                onChange={(e) => setSplitPath(e.target.value)}
              >
                <option value="/files">Files</option>
                <option value="/reviews">Reviews</option>
                <option value="/runs/new">New Run</option>
                <option value="/knowledge">Knowledge</option>
                <option value="/runs">Runs</option>
                <option value="/bots">Bots</option>
                <option value="/routines">Routines</option>
                <option value="/providers">Models</option>
                <option value="/connectors">Connectors</option>
                <option value="/connect">Devices</option>
                <option value="/studio/settings">Settings</option>
                {runs.slice(0, 20).map(({ id }) => (
                  <option key={id} value={`/runs/${encodeURIComponent(id)}`}>{id}</option>
                ))}
              </select>
              <div className="row gap">
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => {
                    const prev = path;
                    navigate(splitPath);
                    setSplitPath(prev);
                  }}
                >
                  Swap
                </button>
                <button
                  type="button"
                  className="icon"
                  aria-label="Close split pane"
                  onClick={() => setSplitPath(null)}
                >
                  <X size={13} />
                </button>
              </div>
            </div>
            <div key={`split:${splitPath}`} className="route ws-pane-scroll">
              {renderPage(splitPath)}
            </div>
          </div>
        </Panel>
      </PanelGroup>
    </div>
  );
}
