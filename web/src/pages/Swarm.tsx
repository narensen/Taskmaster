import { useMemo, useState } from "react";
import { Activity, AlertTriangle, RefreshCw, Search } from "lucide-react";
import { workspaceCall } from "../workspaceCall";
import { Empty, Loading, Problem, useLoad } from "../ui";
import "./Swarm.css";

type MetricKind = "seconds" | "tokens";
type GroupBy = "model" | "agent" | "harness";
type SortKey = "calls" | "seconds" | "total_tokens" | "failed" | "completed" | "label";

interface Metric {
  value: number | null;
  known: number;
  unknown: number;
}

interface Row {
  agent: string | null;
  harness: string | null;
  model: string | null;
  calls: number;
  completed: number;
  failed: number;
  outcome_unknown: number;
  seconds: Metric;
  input_tokens: Metric;
  output_tokens: Metric;
  cache_read_tokens: Metric;
  cache_write_tokens: Metric;
  total_tokens: Metric;
}

interface Run {
  id: string;
  ledger: string;
  events: string;
  calls: number;
  malformed_lines: number;
}

interface Unknowns {
  missing_ledger_runs?: string[];
  empty_ledger_runs?: string[];
  malformed_lines?: number;
  fields?: Record<string, number>;
}

interface SwarmReport {
  schema_version?: number;
  source?: string;
  runs?: Run[];
  rows?: Row[];
  totals?: Row;
  unknowns?: Unknowns;
}

type Aggregate = Pick<
  Row,
  | "calls"
  | "completed"
  | "failed"
  | "outcome_unknown"
  | "seconds"
  | "input_tokens"
  | "output_tokens"
  | "cache_read_tokens"
  | "cache_write_tokens"
  | "total_tokens"
>;

interface Group {
  id: string;
  label: string;
  unknown: boolean;
  rows: Row[];
  totals: Aggregate;
}

const UNKNOWN = "\u0000unknown";
const EMPTY_METRIC: Metric = { value: null, known: 0, unknown: 0 };

const GROUPS: { id: GroupBy; label: string }[] = [
  { id: "model", label: "Model" },
  { id: "agent", label: "Agent" },
  { id: "harness", label: "Harness" },
];

const SORTS: { id: SortKey; label: string }[] = [
  { id: "calls", label: "Calls (most first)" },
  { id: "total_tokens", label: "Total tokens (most first)" },
  { id: "seconds", label: "Time (longest first)" },
  { id: "failed", label: "Failed calls (most first)" },
  { id: "completed", label: "Completed calls (most first)" },
  { id: "label", label: "Name (A–Z)" },
];

const UNKNOWN_FIELDS: [string, string][] = [
  ["model", "model"],
  ["outcome", "outcome"],
  ["timing", "timing"],
  ["tokens", "tokens"],
];

function cleanLabel(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const text = value.trim();
  return text ? text : null;
}

function safeCount(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function metricOf(value: unknown): Metric {
  if (!value || typeof value !== "object") return EMPTY_METRIC;
  const raw = value as Partial<Metric>;
  return {
    value: typeof raw.value === "number" && Number.isFinite(raw.value) ? raw.value : null,
    known: safeCount(raw.known),
    unknown: safeCount(raw.unknown),
  };
}

function normalizeRow(row: Row): Row {
  return {
    agent: cleanLabel(row.agent),
    harness: cleanLabel(row.harness),
    model: cleanLabel(row.model),
    calls: safeCount(row.calls),
    completed: safeCount(row.completed),
    failed: safeCount(row.failed),
    outcome_unknown: safeCount(row.outcome_unknown),
    seconds: metricOf(row.seconds),
    input_tokens: metricOf(row.input_tokens),
    output_tokens: metricOf(row.output_tokens),
    cache_read_tokens: metricOf(row.cache_read_tokens),
    cache_write_tokens: metricOf(row.cache_write_tokens),
    total_tokens: metricOf(row.total_tokens),
  };
}

function sumMetric(metrics: Metric[]): Metric {
  let value = 0;
  let hasValue = false;
  let known = 0;
  let unknown = 0;
  for (const metric of metrics) {
    if (metric.value !== null) {
      value += metric.value;
      hasValue = true;
    }
    known += metric.known;
    unknown += metric.unknown;
  }
  return { value: hasValue ? value : null, known, unknown };
}

function aggregateRows(rows: Row[]): Aggregate {
  return {
    calls: rows.reduce((sum, row) => sum + row.calls, 0),
    completed: rows.reduce((sum, row) => sum + row.completed, 0),
    failed: rows.reduce((sum, row) => sum + row.failed, 0),
    outcome_unknown: rows.reduce((sum, row) => sum + row.outcome_unknown, 0),
    seconds: sumMetric(rows.map((row) => row.seconds)),
    input_tokens: sumMetric(rows.map((row) => row.input_tokens)),
    output_tokens: sumMetric(rows.map((row) => row.output_tokens)),
    cache_read_tokens: sumMetric(rows.map((row) => row.cache_read_tokens)),
    cache_write_tokens: sumMetric(rows.map((row) => row.cache_write_tokens)),
    total_tokens: sumMetric(rows.map((row) => row.total_tokens)),
  };
}

function formatInteger(value: number): string {
  return (Number.isFinite(value) ? Math.trunc(value) : 0).toLocaleString("en-US");
}

function formatMetricValue(value: number, kind: MetricKind): string {
  if (kind === "seconds") return `${value.toFixed(2)}s`;
  if (Number.isInteger(value)) return value.toLocaleString("en-US");
  return value.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

function matchesFilter(selected: string, value: string | null): boolean {
  if (selected === "all") return true;
  if (selected === UNKNOWN) return value === null;
  return value === selected;
}

function filterOptions(rows: Row[], field: GroupBy): { value: string; label: string }[] {
  const values = new Set<string>();
  let hasUnknown = false;
  for (const row of rows) {
    const value = row[field];
    if (value === null) hasUnknown = true;
    else values.add(value);
  }
  const options = [...values]
    .sort((a, b) => a.localeCompare(b))
    .map((value) => ({ value, label: value }));
  if (hasUnknown) options.push({ value: UNKNOWN, label: "Unknown" });
  return options;
}

function groupRows(rows: Row[], groupBy: GroupBy): Group[] {
  const map = new Map<string, { label: string; unknown: boolean; rows: Row[] }>();
  for (const row of rows) {
    const value = row[groupBy];
    const id = value === null ? UNKNOWN : value;
    const existing = map.get(id);
    if (existing) existing.rows.push(row);
    else map.set(id, { label: value ?? "Unknown", unknown: value === null, rows: [row] });
  }
  return [...map.entries()].map(([id, entry]) => ({
    id,
    label: entry.label,
    unknown: entry.unknown,
    rows: entry.rows,
    totals: aggregateRows(entry.rows),
  }));
}

function compareNullableDesc(a: number | null, b: number | null): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return b - a;
}

function aggregateSortValue(totals: Aggregate, key: SortKey): number | null {
  switch (key) {
    case "calls":
      return totals.calls;
    case "completed":
      return totals.completed;
    case "failed":
      return totals.failed;
    case "seconds":
      return totals.seconds.value;
    case "total_tokens":
      return totals.total_tokens.value;
    case "label":
      return null;
  }
}

function rowSortValue(row: Row, key: SortKey): number | null {
  switch (key) {
    case "calls":
      return row.calls;
    case "completed":
      return row.completed;
    case "failed":
      return row.failed;
    case "seconds":
      return row.seconds.value;
    case "total_tokens":
      return row.total_tokens.value;
    case "label":
      return null;
  }
}

function rowSortLabel(row: Row): string {
  return [row.agent ?? "Unknown", row.harness ?? "Unknown", row.model ?? "Unknown"].join(" ");
}

function sortGroups(groups: Group[], sort: SortKey): Group[] {
  return [...groups].sort((a, b) => {
    if (sort === "label") return a.label.localeCompare(b.label) || a.id.localeCompare(b.id);
    return (
      compareNullableDesc(aggregateSortValue(a.totals, sort), aggregateSortValue(b.totals, sort)) ||
      a.label.localeCompare(b.label) ||
      a.id.localeCompare(b.id)
    );
  });
}

function sortRows(rows: Row[], sort: SortKey): Row[] {
  return [...rows].sort((a, b) => {
    if (sort === "label") return rowSortLabel(a).localeCompare(rowSortLabel(b));
    return (
      compareNullableDesc(rowSortValue(a, sort), rowSortValue(b, sort)) ||
      rowSortLabel(a).localeCompare(rowSortLabel(b))
    );
  });
}

function groupByTitle(groupBy: GroupBy): string {
  return groupBy === "model" ? "model" : groupBy === "agent" ? "agent" : "harness";
}

function Meter({ bar }: { bar?: number }) {
  if (bar === undefined) return null;
  return (
    <span className="swarm-meter" aria-hidden="true">
      <span style={{ width: `${bar}%` }} />
    </span>
  );
}

function MetricValue({ metric, kind, bar }: { metric: Metric; kind: MetricKind; bar?: number }) {
  const value = metric.value;
  return (
    <span className={`swarm-metric ${value === null ? "is-unknown" : ""}`}>
      <span className="swarm-num">{value === null ? "Unknown" : formatMetricValue(value, kind)}</span>
      {value !== null && metric.unknown > 0 && (
        <span className="swarm-metric-note">{formatInteger(metric.unknown)} unknown</span>
      )}
      <Meter bar={bar} />
    </span>
  );
}

function CountValue({ value, bar }: { value: number; bar?: number }) {
  return (
    <span className="swarm-metric">
      <span className="swarm-num">{formatInteger(value)}</span>
      <Meter bar={bar} />
    </span>
  );
}

function LabelValue({ value }: { value: string | null }) {
  if (value === null) return <span className="swarm-unknown">Unknown</span>;
  return <span className="mono">{value}</span>;
}

export function Swarm() {
  const report = useLoad(() => workspaceCall<SwarmReport>("/api/swarm/report", {}), []);
  const [query, setQuery] = useState("");
  const [agentFilter, setAgentFilter] = useState("all");
  const [harnessFilter, setHarnessFilter] = useState("all");
  const [modelFilter, setModelFilter] = useState("all");
  const [groupBy, setGroupBy] = useState<GroupBy>("model");
  const [sort, setSort] = useState<SortKey>("calls");
  const [groupLimit, setGroupLimit] = useState(100);
  const [rowLimit, setRowLimit] = useState(100);

  const data = report.data;
  const rows = useMemo(() => {
    const raw = Array.isArray(data?.rows) ? data.rows : [];
    return raw.filter((row): row is Row => !!row && typeof row === "object").map(normalizeRow);
  }, [data]);
  const runs = useMemo(() => {
    const raw = Array.isArray(data?.runs) ? data.runs : [];
    return raw.filter((run): run is Run => !!run && typeof run === "object");
  }, [data]);

  const agentOptions = useMemo(() => filterOptions(rows, "agent"), [rows]);
  const harnessOptions = useMemo(() => filterOptions(rows, "harness"), [rows]);
  const modelOptions = useMemo(() => filterOptions(rows, "model"), [rows]);

  const trimmedQuery = query.trim().toLowerCase();
  const isFiltered =
    trimmedQuery !== "" || agentFilter !== "all" || harnessFilter !== "all" || modelFilter !== "all";

  const filteredRows = useMemo(
    () =>
      rows.filter((row) => {
        if (!matchesFilter(agentFilter, row.agent)) return false;
        if (!matchesFilter(harnessFilter, row.harness)) return false;
        if (!matchesFilter(modelFilter, row.model)) return false;
        if (!trimmedQuery) return true;
        const haystack = [
          row.agent ?? "Unknown",
          row.harness ?? "Unknown",
          row.model ?? "Unknown",
        ]
          .join(" ")
          .toLowerCase();
        return haystack.includes(trimmedQuery);
      }),
    [rows, agentFilter, harnessFilter, modelFilter, trimmedQuery],
  );

  const totals = useMemo(() => {
    if (isFiltered) return aggregateRows(filteredRows);
    if (data?.totals && typeof data.totals === "object") {
      return aggregateRows([normalizeRow(data.totals)]);
    }
    return aggregateRows(rows);
  }, [data, filteredRows, isFiltered, rows]);

  const groups = useMemo(() => groupRows(filteredRows, groupBy), [filteredRows, groupBy]);
  const sortedGroups = useMemo(() => sortGroups(groups, sort), [groups, sort]);
  const sortedRows = useMemo(() => sortRows(filteredRows, sort), [filteredRows, sort]);

  const meterKey: SortKey | null = sort === "label" ? null : sort;
  const meterMax = useMemo(() => {
    if (meterKey === null) return 0;
    return sortedGroups.reduce((max, group) => {
      const value = aggregateSortValue(group.totals, meterKey);
      return value !== null && value > max ? value : max;
    }, 0);
  }, [meterKey, sortedGroups]);

  const barFor = (key: SortKey, value: number | null | undefined): number | undefined => {
    if (sort !== key || value === null || value === undefined || meterMax <= 0) return undefined;
    return Math.max(0, Math.min(100, (value / meterMax) * 100));
  };

  const unknowns = data?.unknowns;
  const missingLedgerRuns = Array.isArray(unknowns?.missing_ledger_runs)
    ? unknowns.missing_ledger_runs.filter((id): id is string => typeof id === "string")
    : [];
  const emptyLedgerRuns = Array.isArray(unknowns?.empty_ledger_runs)
    ? unknowns.empty_ledger_runs.filter((id): id is string => typeof id === "string")
    : [];
  const malformedLines = safeCount(unknowns?.malformed_lines);
  const unknownFields = unknowns?.fields && typeof unknowns.fields === "object" ? unknowns.fields : {};
  const fieldEntries = UNKNOWN_FIELDS.map(([key, label]) => ({
    key,
    label,
    count: safeCount(unknownFields[key]),
  })).filter((entry) => entry.count > 0);
  const hasUnknowns =
    missingLedgerRuns.length > 0 ||
    emptyLedgerRuns.length > 0 ||
    malformedLines > 0 ||
    fieldEntries.length > 0;

  const clearFilters = () => {
    setQuery("");
    setAgentFilter("all");
    setHarnessFilter("all");
    setModelFilter("all");
  };

  const hasAnyData = rows.length > 0 || runs.length > 0;
  const hasLedger = runs.filter((run) => run.ledger === "present").length;
  const sortLabel = SORTS.find((item) => item.id === sort)?.label ?? "Calls (most first)";
  const groupTitle = groupByTitle(groupBy);
  const plural = (count: number, one: string, many: string) =>
    `${formatInteger(count)} ${count === 1 ? one : many}`;

  return (
    <div
      className="page swarm-page"
      data-testid="swarm-page"
      aria-busy={report.loading && !!data}
    >
      <header className="page-head swarm-head">
        <div className="grow">
          <h1>Swarm</h1>
          <p className="page-lede">
            Calls, outcomes, time and tokens by agent, harness and model, read from local run
            ledgers. No prompts, transcripts, network or telemetry.
          </p>
          {data?.source && (
            <p className="muted small swarm-source">
              <span>Source</span>
              <span className="mono">{data.source}</span>
            </p>
          )}
        </div>
        <div className="page-head-actions">
          <button
            type="button"
            className="ghost small"
            onClick={() => void report.reload()}
            disabled={report.loading}
            aria-label="Refresh swarm report"
          >
            <RefreshCw
              size={13}
              className={report.loading ? "spin-ico" : ""}
              aria-hidden
            />
            {report.loading && data ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </header>

      {!data && report.loading && (
        <Loading rows={4} tall label="Loading swarm report" />
      )}
      {!data && !report.loading && !!report.error && (
        <Problem error={report.error} onRetry={() => void report.reload()} />
      )}
      {!data && !report.loading && !report.error && (
        <Empty
          title="No runs to report"
          icon={<Activity size={18} strokeWidth={1.5} />}
          action={
            <button type="button" className="ghost small" onClick={() => void report.reload()}>
              Refresh
            </button>
          }
        >
          Run a swarm and refresh to see totals and comparisons from its ledger rows.
        </Empty>
      )}

      {data && !hasAnyData && (
        <Empty
          title="No runs to report"
          icon={<Activity size={18} strokeWidth={1.5} />}
          action={
            <button type="button" className="ghost small" onClick={() => void report.reload()}>
              Refresh
            </button>
          }
        >
          Run a swarm and refresh to see totals and comparisons from its ledger rows.
        </Empty>
      )}

      {data && hasAnyData && (
        <>
          {!!report.error && (
            <Problem error={report.error} onRetry={() => void report.reload()} />
          )}

          <section className="swarm-section swarm-totals" aria-labelledby="swarm-totals-heading">
            <div className="swarm-section-head">
              <h2 id="swarm-totals-heading">Totals</h2>
              {isFiltered && (
                <span className="swarm-section-note">Filtered to matching rows</span>
              )}
            </div>
            <div className="swarm-totals-panel">
              <dl className="swarm-stats">
                <div className="swarm-stat">
                  <dt>Calls</dt>
                  <dd>
                    <span className="swarm-stat-value">{formatInteger(totals.calls)}</span>
                    <span className="swarm-stat-note">
                      {isFiltered
                        ? `${formatInteger(filteredRows.length)} of ${formatInteger(rows.length)} rows`
                        : plural(rows.length, "row", "rows")}
                    </span>
                  </dd>
                </div>
                <div className="swarm-stat">
                  <dt>Completed</dt>
                  <dd>
                    <span className="swarm-stat-value">{formatInteger(totals.completed)}</span>
                  </dd>
                </div>
                <div className="swarm-stat">
                  <dt>Failed</dt>
                  <dd>
                    <span className="swarm-stat-value">{formatInteger(totals.failed)}</span>
                  </dd>
                </div>
                <div className="swarm-stat">
                  <dt>Outcome unknown</dt>
                  <dd>
                    <span className="swarm-stat-value">
                      {formatInteger(totals.outcome_unknown)}
                    </span>
                  </dd>
                </div>
                <div className="swarm-stat">
                  <dt>Time</dt>
                  <dd>
                    <MetricValue metric={totals.seconds} kind="seconds" />
                  </dd>
                </div>
                <div className="swarm-stat">
                  <dt>Total tokens</dt>
                  <dd>
                    <MetricValue metric={totals.total_tokens} kind="tokens" />
                  </dd>
                </div>
              </dl>
              <div className="swarm-token-block">
                <span className="swarm-block-label">Token breakdown</span>
                <dl className="swarm-token-split">
                  {(
                    [
                      ["Input", totals.input_tokens],
                      ["Output", totals.output_tokens],
                      ["Cache read", totals.cache_read_tokens],
                      ["Cache write", totals.cache_write_tokens],
                    ] as const
                  ).map(([label, metric]) => (
                    <div className="swarm-token-part" key={label}>
                      <dt>{label}</dt>
                      <dd>
                        <MetricValue metric={metric} kind="tokens" />
                      </dd>
                    </div>
                  ))}
                </dl>
              </div>
            </div>
          </section>

          {hasUnknowns && (
            <section className="swarm-notes" aria-labelledby="swarm-notes-heading">
              <div className="swarm-notes-head">
                <AlertTriangle size={15} aria-hidden />
                <h2 id="swarm-notes-heading">Unknown data</h2>
              </div>
              <ul className="swarm-note-list">
                {missingLedgerRuns.map((id) => (
                  <li key={`missing-${id}`}>
                    <span className="mono">{id}</span> has no <span className="mono">ledger.jsonl</span>;
                    its agent and model completions, failures, timing and tokens are unknown.
                  </li>
                ))}
                {emptyLedgerRuns.map((id) => (
                  <li key={`empty-${id}`}>
                    <span className="mono">{id}</span> has an empty or unusable{" "}
                    <span className="mono">ledger.jsonl</span>; its agent and model metrics are
                    unknown.
                  </li>
                ))}
                {malformedLines > 0 && (
                  <li>
                    {formatInteger(malformedLines)} malformed ledger{" "}
                    {malformedLines === 1 ? "line was" : "lines were"} skipped.
                  </li>
                )}
                {fieldEntries.length > 0 && (
                  <li>
                    Ledger records with unknown fields:{" "}
                    {fieldEntries.map((entry) => `${entry.label}: ${formatInteger(entry.count)}`).join(", ")}.
                  </li>
                )}
              </ul>
              <p className="swarm-notes-foot small muted">
                Unknown values are never counted as zero.
                {isFiltered ? " These notes cover the whole report, not the current filter." : ""}
              </p>
            </section>
          )}

          {rows.length === 0 ? (
            <Empty
              title="No ledger rows yet"
              icon={<Activity size={18} strokeWidth={1.5} />}
            >
              No run in this project has a readable ledger.jsonl yet, so there are no agent or
              model metrics to compare.
            </Empty>
          ) : (
            <>
              <section className="swarm-controls" aria-label="Report filters and comparison controls">
                <div className="search-field swarm-search">
                  <Search size={15} aria-hidden />
                  <input
                    className="search"
                    type="search"
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Search agent, model"
                    aria-label="Search agent, harness or model"
                    autoComplete="off"
                  />
                </div>
                <label className="swarm-field">
                  <span className="swarm-field-label">Agent</span>
                  <select
                    value={agentFilter}
                    onChange={(event) => setAgentFilter(event.target.value)}
                    aria-label="Filter by agent"
                  >
                    <option value="all">All agents</option>
                    {agentOptions.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="swarm-field">
                  <span className="swarm-field-label">Harness</span>
                  <select
                    value={harnessFilter}
                    onChange={(event) => setHarnessFilter(event.target.value)}
                    aria-label="Filter by harness"
                  >
                    <option value="all">All harnesses</option>
                    {harnessOptions.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="swarm-field">
                  <span className="swarm-field-label">Model</span>
                  <select
                    value={modelFilter}
                    onChange={(event) => setModelFilter(event.target.value)}
                    aria-label="Filter by model"
                  >
                    <option value="all">All models</option>
                    {modelOptions.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
                <div className="swarm-field swarm-compare-field">
                  <span className="swarm-field-label" id="swarm-compare-label">
                    Compare by
                  </span>
                  <div className="seg" role="group" aria-labelledby="swarm-compare-label">
                    {GROUPS.map((group) => (
                      <button
                        type="button"
                        key={group.id}
                        className={groupBy === group.id ? "on" : ""}
                        aria-pressed={groupBy === group.id}
                        onClick={() => setGroupBy(group.id)}
                      >
                        {group.label}
                      </button>
                    ))}
                  </div>
                </div>
                <label className="swarm-field swarm-sort-field">
                  <span className="swarm-field-label">Sort by</span>
                  <select
                    value={sort}
                    onChange={(event) => setSort(event.target.value as SortKey)}
                    aria-label="Sort comparison and rows"
                  >
                    {SORTS.map((option) => (
                      <option key={option.id} value={option.id}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
                {isFiltered && (
                  <button
                    type="button"
                    className="ghost small swarm-clear"
                    onClick={clearFilters}
                  >
                    Clear filters
                  </button>
                )}
              </section>

              <p className="small muted swarm-result-status" role="status">
                Showing {formatInteger(filteredRows.length)} of {formatInteger(rows.length)}{" "}
                {rows.length === 1 ? "row" : "rows"}
                {isFiltered ? " matching the current filters" : ""}.
              </p>

              {filteredRows.length === 0 ? (
                <Empty
                  title="No rows match these filters"
                  icon={<Search size={18} strokeWidth={1.5} />}
                  action={
                    <button type="button" className="ghost small" onClick={clearFilters}>
                      Clear filters
                    </button>
                  }
                >
                  Try a different search or clear the filters to see every agent and model.
                </Empty>
              ) : (
                <>
                  <section className="swarm-section" aria-labelledby="swarm-compare-heading">
                    <div className="swarm-section-head">
                      <h2 id="swarm-compare-heading">Compare by {groupTitle}</h2>
                      <span className="swarm-section-note">
                        {plural(sortedGroups.length, "group", "groups")} · {sortLabel}
                      </span>
                    </div>
                    <div
                      className="swarm-table-wrap"
                      role="region"
                      aria-label={`${groupTitle} comparison table scroll area`}
                      tabIndex={0}
                    >
                      <table className="swarm-table swarm-compare-table">
                        <caption className="sr-only">
                          Comparison by {groupTitle}
                        </caption>
                        <thead>
                          <tr>
                            <th scope="col">{groupTitle[0]!.toUpperCase() + groupTitle.slice(1)}</th>
                            <th scope="col" className="swarm-num-col">Calls</th>
                            <th scope="col" className="swarm-num-col">Completed</th>
                            <th scope="col" className="swarm-num-col">Failed</th>
                            <th scope="col" className="swarm-num-col">Outcome unknown</th>
                            <th scope="col" className="swarm-num-col">Time</th>
                            <th scope="col" className="swarm-num-col">Total tokens</th>
                          </tr>
                        </thead>
                        <tbody>
                          {sortedGroups.slice(0, groupLimit).map((group) => (
                            <tr key={group.id}>
                              <th scope="row">
                                {group.unknown ? (
                                  <span className="swarm-unknown">Unknown</span>
                                ) : (
                                  <span className="mono swarm-primary">{group.label}</span>
                                )}
                                <span className="swarm-sub">
                                  {plural(group.rows.length, "row", "rows")}
                                </span>
                              </th>
                              <td className="swarm-num-cell">
                                <CountValue
                                  value={group.totals.calls}
                                  bar={barFor("calls", group.totals.calls)}
                                />
                              </td>
                              <td className="swarm-num-cell">
                                <CountValue
                                  value={group.totals.completed}
                                  bar={barFor("completed", group.totals.completed)}
                                />
                              </td>
                              <td className="swarm-num-cell">
                                <CountValue
                                  value={group.totals.failed}
                                  bar={barFor("failed", group.totals.failed)}
                                />
                              </td>
                              <td className="swarm-num-cell">
                                <CountValue value={group.totals.outcome_unknown} />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue
                                  metric={group.totals.seconds}
                                  kind="seconds"
                                  bar={barFor("seconds", group.totals.seconds.value)}
                                />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue
                                  metric={group.totals.total_tokens}
                                  kind="tokens"
                                  bar={barFor("total_tokens", group.totals.total_tokens.value)}
                                />
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                    {sortedGroups.length > groupLimit && (
                      <div className="row gap" style={{ justifyContent: "center", marginTop: 8 }}>
                        <button type="button" className="small" onClick={() => setGroupLimit((n) => n + 100)}>
                          Show more groups ({sortedGroups.length - groupLimit} remaining)
                        </button>
                      </div>
                    )}
                  </section>

                  <section className="swarm-section" aria-labelledby="swarm-rows-heading">
                    <div className="swarm-section-head">
                      <h2 id="swarm-rows-heading">Agent and model rows</h2>
                      <span className="swarm-section-note">
                        {plural(sortedRows.length, "row", "rows")}
                      </span>
                    </div>
                    <div
                      className="swarm-table-wrap"
                      role="region"
                      aria-label="Agent and model rows table scroll area"
                      tabIndex={0}
                    >
                      <table className="swarm-table swarm-rows-table">
                        <caption className="sr-only">
                          Agent, harness and model metrics
                        </caption>
                        <thead>
                          <tr>
                            <th scope="col">Agent</th>
                            <th scope="col">Harness</th>
                            <th scope="col">Model</th>
                            <th scope="col" className="swarm-num-col">Calls</th>
                            <th scope="col" className="swarm-num-col">Completed</th>
                            <th scope="col" className="swarm-num-col">Failed</th>
                            <th scope="col" className="swarm-num-col">Outcome unknown</th>
                            <th scope="col" className="swarm-num-col">Time</th>
                            <th scope="col" className="swarm-num-col">Input tokens</th>
                            <th scope="col" className="swarm-num-col">Output tokens</th>
                            <th scope="col" className="swarm-num-col">Cache read</th>
                            <th scope="col" className="swarm-num-col">Cache write</th>
                            <th scope="col" className="swarm-num-col">Total tokens</th>
                          </tr>
                        </thead>
                        <tbody>
                          {sortedRows.slice(0, rowLimit).map((row, index) => (
                            <tr key={`${row.agent ?? ""}|${row.harness ?? ""}|${row.model ?? ""}|${index}`}>
                              <th scope="row">
                                <LabelValue value={row.agent} />
                              </th>
                              <td>
                                <LabelValue value={row.harness} />
                              </td>
                              <td>
                                <LabelValue value={row.model} />
                              </td>
                              <td className="swarm-num-cell">{formatInteger(row.calls)}</td>
                              <td className="swarm-num-cell">{formatInteger(row.completed)}</td>
                              <td className="swarm-num-cell">{formatInteger(row.failed)}</td>
                              <td className="swarm-num-cell">{formatInteger(row.outcome_unknown)}</td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.seconds} kind="seconds" />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.input_tokens} kind="tokens" />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.output_tokens} kind="tokens" />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.cache_read_tokens} kind="tokens" />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.cache_write_tokens} kind="tokens" />
                              </td>
                              <td className="swarm-num-cell">
                                <MetricValue metric={row.total_tokens} kind="tokens" />
                              </td>
                            </tr>
                          ))}
                        </tbody>
                        <tfoot>
                          <tr>
                            <th scope="row" colSpan={3}>
                              {isFiltered ? "Filtered total" : "Total"}
                            </th>
                            <td className="swarm-num-cell">{formatInteger(totals.calls)}</td>
                            <td className="swarm-num-cell">{formatInteger(totals.completed)}</td>
                            <td className="swarm-num-cell">{formatInteger(totals.failed)}</td>
                            <td className="swarm-num-cell">{formatInteger(totals.outcome_unknown)}</td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.seconds} kind="seconds" />
                            </td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.input_tokens} kind="tokens" />
                            </td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.output_tokens} kind="tokens" />
                            </td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.cache_read_tokens} kind="tokens" />
                            </td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.cache_write_tokens} kind="tokens" />
                            </td>
                            <td className="swarm-num-cell">
                              <MetricValue metric={totals.total_tokens} kind="tokens" />
                            </td>
                          </tr>
                        </tfoot>
                      </table>
                    </div>
                    {sortedRows.length > rowLimit && (
                      <div className="row gap" style={{ justifyContent: "center", marginTop: 8 }}>
                        <button type="button" className="small" onClick={() => setRowLimit((n) => n + 100)}>
                          Show more rows ({sortedRows.length - rowLimit} remaining)
                        </button>
                      </div>
                    )}
                  </section>
                </>
              )}
            </>
          )}

          {runs.length > 0 && (
            <section className="swarm-section swarm-runs" aria-labelledby="swarm-runs-heading">
              <div className="swarm-section-head">
                <h2 id="swarm-runs-heading">Runs</h2>
                <span className="swarm-section-note">
                  {plural(runs.length, "run", "runs")} · {formatInteger(hasLedger)} with ledger
                </span>
              </div>
              <ul className="swarm-run-list">
                {runs.map((run, index) => {
                  const ledger = typeof run.ledger === "string" && run.ledger ? run.ledger : "unknown";
                  const events = typeof run.events === "string" && run.events ? run.events : "unknown";
                  const calls = safeCount(run.calls);
                  const malformed = safeCount(run.malformed_lines);
                  return (
                    <li key={`${run.id ?? "run"}-${index}`} className="swarm-run">
                      <span className="mono swarm-run-id">{run.id || "Unknown run"}</span>
                      <span className="swarm-run-meta">
                        <span className={ledger === "missing" ? "swarm-run-flag" : undefined}>
                          ledger {ledger}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span>events {events}</span>
                        <span aria-hidden="true">·</span>
                        <span>{plural(calls, "call", "calls")}</span>
                        {malformed > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="swarm-run-flag">
                              {formatInteger(malformed)} malformed{" "}
                              {malformed === 1 ? "line" : "lines"}
                            </span>
                          </>
                        )}
                      </span>
                    </li>
                  );
                })}
              </ul>
              {data.unknowns && !hasUnknowns && (
                <p className="small muted swarm-all-known">
                  No missing ledgers, malformed lines or unknown fields recorded.
                </p>
              )}
            </section>
          )}
        </>
      )}
    </div>
  );
}
