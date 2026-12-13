import { CircleCheck } from "lucide-react";
import { api, PROMOTE_AT } from "../api";
import { Code, Empty, Loading, Problem, useLoad } from "../ui";

export function Errorography({ embedded = false }: { embedded?: boolean } = {}) {
  const book = useLoad(api.errorography, []);
  const models = Object.entries(book.data?.models ?? {}).filter(([, list]) => list.length > 0);

  return (
    <div className={embedded ? "knowledge-embedded" : "page"}>
      {!embedded && (
        <header className="page-head">
          <div className="grow">
            <h1>Mistakes</h1>
            <p className="page-lede">
              Failures each model repeats and what fixed them. After {PROMOTE_AT} occurrences, that model receives the fix before its next unit.
            </p>
          </div>
        </header>
      )}
      {embedded && (
        <p className="muted small" style={{ margin: 0 }}>
          Failures each model repeats and what fixed them. After {PROMOTE_AT} occurrences, that model receives the fix before its next unit.
        </p>
      )}
      <Problem error={book.error} onRetry={book.reload} />
      {book.loading && !book.data && <Loading rows={3} tall label="Loading mistakes" />}
      {book.data && models.length === 0 && (
        <Empty title="No mistakes recorded" icon={<CircleCheck size={18} strokeWidth={1.5} />}>
          Failed checks are recorded here as runs go.
        </Empty>
      )}
      {models.map(([model, list]) => (
        <section key={model} className="model-group">
          <h2 className="section-title">
            <span className="mono">{model}</span>
            <span className="muted small">
              {list.length} mistake{list.length === 1 ? "" : "s"}
            </span>
          </h2>
          <div className="list">
            {[...list]
              .sort((a, b) => b.count - a.count)
              .map((mistake) => (
                <details key={mistake.signature} className="item">
                  <summary>
                    <div className="row between gap wrap">
                      <span className="mono small clip">{mistake.signature}</span>
                      <span className="small muted mono keep">
                        {mistake.count >= PROMOTE_AT ? "warned · " : ""}
                        {mistake.count}×
                      </span>
                    </div>
                  </summary>
                  <div className="stack small">
                    <span className="muted">Last seen as</span>
                    <Code>{mistake.sample}</Code>
                    {mistake.fix && (
                      <>
                        <span className="muted">What fixed it</span>
                        <Code>{mistake.fix}</Code>
                      </>
                    )}
                  </div>
                </details>
              ))}
          </div>
        </section>
      ))}
    </div>
  );
}
