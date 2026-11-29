# `tm-flow` — Local Hybrid Code Knowledge Graph & MCP Retrieval Engine

`tm-flow` is a deterministic, pure-Rust code knowledge graph and hybrid retrieval engine (built on Tree-sitter + multi-language AST-lite + SQLite) that works offline with zero external API keys.

## Retrieval capabilities

- **`smart_context`** — One-shot, token-budgeted context assembler: pulls exact AST body slices (never whole files), callers, callees, type relations, related tests, and cross-workspace hits, reporting naive vs. delivered token savings (`--budget`, `--depth`, `--workspace`).
- **Hybrid `search`** — Combines **BM25** lexical scoring (`name`, `sig`, `doc`, `path`), **identifier-aware subtoken splitting** (`camelCase` / `snake_case`), **hashed character-trigram semantic vectors**, and **graph centrality**.
- **`impact` / Blast Radius** — Transitive reverse impact analysis (`Calls`, `Imports`, `Inherits`, `Implements`, `ContractOf`), public entrypoint detection, risk grading (`low` / `medium` / `high` / `critical`), and affected test discovery.
- **`taint` Trace** — Static source-to-sink dataflow risk trace across function call chains (e.g. request/argv/env inputs reaching exec/eval/raw SQL/DOM/file sinks).
- **25+ languages + Federation** — Tree-sitter AST precision for Python, TypeScript/TSX, JavaScript/JSX, and Rust, plus multi-line heuristic AST-lite symbol/import/call extraction for Go, Java, Kotlin, C/C++, C#, Ruby, PHP, Swift, Scala, Zig, Lua, Shell, Dart, Elixir, Haskell, SQL, GraphQL, Protobuf, Vue, Svelte, and Terraform. Supports multi-repo `--workspace` federation.

## Standalone CLI & MCP server

```bash
# Index a repository into .flow/
tm-flow build .

# Assemble one-shot token-budgeted context for an agent or human
tm-flow smart . "verify jwt session" --budget 4800

# Hybrid search (optionally federated across multiple repos)
tm-flow search . "database migration" --workspace ../other-service

# Reverse blast radius & affected tests for a symbol or file
tm-flow impact . src/auth/jwt.ts

# Static source-to-sink taint scan
tm-flow taint .

# Run as a standalone MCP stdio server for Claude Code, Cursor, Codex, or Antigravity
tm-flow mcp . --workspace ../shared-lib
```

Example MCP client config (`.mcp.json` / Claude Code):

```json
{
  "mcpServers": {
    "tm-flow": {
      "command": "tm-flow",
      "args": ["mcp", "."]
    }
  }
}
```
