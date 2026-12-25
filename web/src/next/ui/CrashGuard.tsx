import { Component, type ReactNode } from "react";

/** Keeps one broken screen from blanking the window. A new `place` tries again. */
export class CrashGuard extends Component<{ place: string; children: ReactNode }, { error: string | null }> {
  state: { error: string | null } = { error: null };

  static getDerivedStateFromError(error: unknown) {
    return { error: error instanceof Error ? error.message : String(error) };
  }

  componentDidUpdate(before: { place: string }) {
    if (before.place !== this.props.place && this.state.error !== null) this.setState({ error: null });
  }

  render() {
    if (this.state.error === null) return this.props.children;
    return (
      <div className="tm-crash" role="alert" data-testid="crash-guard">
        <h1>This screen stopped working</h1>
        <p>Your bots and chats are safe. Reload to carry on.</p>
        <button type="button" className="tm-btn-accent" onClick={() => window.location.reload()}>Reload</button>
        <details>
          <summary>Details</summary>
          <pre className="tm-mono">{this.state.error}</pre>
        </details>
      </div>
    );
  }
}
