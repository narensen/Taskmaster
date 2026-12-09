import { useEffect, useState } from "react";
import { Shield, Tag, Trash2 } from "lucide-react";
import { api, type CredRuleView, type ModelPricingRuleView } from "../api";
import { toast } from "../overlay";

export function CredProxyPricingSection() {
  const [credRules, setCredRules] = useState<CredRuleView[]>([]);
  const [hostPattern, setHostPattern] = useState("");
  const [headerName, setHeaderName] = useState("Authorization");
  const [secretKey, setSecretKey] = useState("");
  const [schemePrefix, setSchemePrefix] = useState("Bearer ");

  const [pricingRules, setPricingRules] = useState<ModelPricingRuleView[]>([]);
  const [modelPattern, setModelPattern] = useState("");
  const [alias, setAlias] = useState("");
  const [inRate, setInRate] = useState("");
  const [outRate, setOutRate] = useState("");

  useEffect(() => {
    void api.credProxyRules().then(setCredRules).catch(() => null);
    void api.pricingRules().then(setPricingRules).catch(() => null);
  }, []);

  return (
    <section id="proxy-pricing" className="settings-section" aria-labelledby="h-proxy-pricing">
      <div className="settings-head">
        <h2 className="section-title" id="h-proxy-pricing">Outbound Credential Proxy &amp; Model Pricing</h2>
        <p className="muted small">Inject vaulted credentials strictly into allowlisted HTTPS hosts, and configure custom model pricing rates or display aliases.</p>
      </div>
      <div className="settings-body stack" style={{ gap: 14 }}>
        <div className="card stack" style={{ gap: 8 }} data-testid="cred-proxy-panel">
          <div className="row gap">
            <Shield size={14} aria-hidden />
            <strong className="small">Outbound Credential Proxy ({credRules.length})</strong>
          </div>
          <form
            className="row gap wrap"
            onSubmit={(e) => {
              e.preventDefault();
              if (!hostPattern.trim() || !secretKey.trim()) return;
              void api
                .upsertCredProxyRule({
                  host_pattern: hostPattern.trim(),
                  header_name: headerName.trim() || "Authorization",
                  secret_key: secretKey.trim(),
                  scheme_prefix: schemePrefix,
                  enabled: true,
                })
                .then((r) => {
                  setCredRules(r.rules);
                  setHostPattern("");
                  setSecretKey("");
                  toast("Saved credential proxy rule");
                })
                .catch((err) => toast("Rule error", String(err)));
            }}
          >
            <input placeholder="Host glob (e.g. api.stripe.com)" value={hostPattern} onChange={(e) => setHostPattern(e.target.value)} style={{ flex: 1, minWidth: 160 }} />
            <input placeholder="Header name" value={headerName} onChange={(e) => setHeaderName(e.target.value)} style={{ width: 130 }} />
            <input placeholder="Prefix (Bearer )" value={schemePrefix} onChange={(e) => setSchemePrefix(e.target.value)} style={{ width: 110 }} />
            <input placeholder="Vault key name" value={secretKey} onChange={(e) => setSecretKey(e.target.value)} style={{ width: 140 }} />
            <button type="submit" className="btn small" disabled={!hostPattern.trim() || !secretKey.trim()}>Add rule</button>
          </form>
          {credRules.map((r) => (
            <div key={r.id} className="diag-proc-row small">
              <span className="mono strong">{r.host_pattern}</span>
              <span className="muted mono">{r.header_name}: {r.scheme_prefix}••• ({r.secret_key})</span>
              <button
                type="button"
                className="ghost small"
                style={{ marginLeft: "auto" }}
                onClick={() => void api.deleteCredProxyRule(r.id).then(() => setCredRules((p) => p.filter((x) => x.id !== r.id)))}
              >
                <Trash2 size={12} aria-hidden />
              </button>
            </div>
          ))}
        </div>

        <div className="card stack" style={{ gap: 8 }} data-testid="model-pricing-panel">
          <div className="row gap">
            <Tag size={14} aria-hidden />
            <strong className="small">Custom Model Pricing &amp; Aliases ({pricingRules.length})</strong>
          </div>
          <form
            className="row gap wrap"
            onSubmit={(e) => {
              e.preventDefault();
              if (!modelPattern.trim()) return;
              void api
                .upsertPricingRule({
                  model_pattern: modelPattern.trim(),
                  alias: alias.trim() || undefined,
                  input_per_1m: inRate ? Number(inRate) : undefined,
                  output_per_1m: outRate ? Number(outRate) : undefined,
                })
                .then((rules) => {
                  setPricingRules(rules);
                  setModelPattern("");
                  setAlias("");
                  setInRate("");
                  setOutRate("");
                  toast("Saved model pricing rule");
                })
                .catch((err) => toast("Pricing error", String(err)));
            }}
          >
            <input placeholder="Model glob (e.g. ollama/*)" value={modelPattern} onChange={(e) => setModelPattern(e.target.value)} style={{ flex: 1, minWidth: 160 }} />
            <input placeholder="Display alias" value={alias} onChange={(e) => setAlias(e.target.value)} style={{ width: 140 }} />
            <input placeholder="$/1M in" value={inRate} onChange={(e) => setInRate(e.target.value)} style={{ width: 90 }} />
            <input placeholder="$/1M out" value={outRate} onChange={(e) => setOutRate(e.target.value)} style={{ width: 90 }} />
            <button type="submit" className="btn small" disabled={!modelPattern.trim()}>Save rate</button>
          </form>
          {pricingRules.map((pr) => (
            <div key={pr.id} className="diag-proc-row small">
              <span className="mono strong">{pr.model_pattern}</span>
              {pr.alias && <span className="badge quiet">{pr.alias}</span>}
              <span className="muted mono">
                {pr.input_per_1m !== undefined ? `$${pr.input_per_1m}/M in` : ""}
                {pr.output_per_1m !== undefined ? ` · $${pr.output_per_1m}/M out` : ""}
              </span>
              <button
                type="button"
                className="ghost small"
                style={{ marginLeft: "auto" }}
                onClick={() => void api.deletePricingRule(pr.id).then(setPricingRules)}
              >
                <Trash2 size={12} aria-hidden />
              </button>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
