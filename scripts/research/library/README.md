# Local arXiv paper library

A small offline-first CLI built only from the Python standard library. It searches
the arXiv Atom API only when you explicitly pass `--online`, saves selected
papers to a private local SQLite database, deduplicates them by canonical arXiv
ID, searches the saved library offline, and exports Markdown citations.

It stores metadata only. It never downloads PDFs or other paper files, and it
makes no network request unless `--online` is passed on the command line. Each
online command makes at most one API request, with a timeout (20 seconds by
default).

## Quick start

Search arXiv explicitly (nothing is saved yet):

```bash
python3 scripts/research/library/library.py search --online "attention is all you need" --limit 5
```

Save the arXiv IDs you selected:

```bash
python3 scripts/research/library/library.py save --online 1706.03762
```

Search your local library offline, list it, and export citations:

```bash
python3 scripts/research/library/library.py search transformer
python3 scripts/research/library/library.py list
python3 scripts/research/library/library.py export --out citations.md
```

Use `--db PATH` on `search`, `save`, `list`, or `export` to point at a different
database. Otherwise the database is:

```text
$XDG_DATA_HOME/taskmaster/research-library.sqlite3
```

or `~/.local/share/taskmaster/research-library.sqlite3` when `XDG_DATA_HOME` is
unset. The database file is created with mode `0600` (and a newly created parent
directory with mode `0700`).

## Commands

### `search`

```bash
library.py search [--online] [--limit N] [--timeout SECONDS] [--raw-query] QUERY...
```

- Without `--online`, searches saved papers offline. All whitespace-separated
  terms must match somewhere in the title, abstract, authors, categories, arXiv
  ID, DOI, journal reference, or comment. `%` and `_` are matched literally.
  The default limit is 20.
- With `--online`, queries the arXiv API once and prints candidates without
  saving anything. The default limit is 10, and the maximum is 100.
- By default the online query is sent as an arXiv phrase search (`all:"..."`).
  Use `--raw-query` to pass arXiv API query syntax verbatim, for example
  `au:Vaswani AND ti:attention`.

### `save`

```bash
library.py save --online [--timeout SECONDS] ARXIV_ID...
```

Fetches metadata for the explicitly listed IDs and saves or updates them.
`--online` is required. IDs may be plain IDs, `arXiv:` identifiers, versioned
IDs, or arXiv abstract/PDF URLs; they are normalized to lowercase canonical IDs
without version suffixes. PDF URLs are only parsed for the arXiv ID and are
never fetched.

Re-saving an existing paper updates its metadata instead of creating a
duplicate. Duplicate IDs in the same invocation are collapsed before the
request. Up to 100 unique IDs are allowed per invocation.

### `list`

```bash
library.py list [--limit N]
```

Lists saved papers newest-first by publication date without any network call.
The default limit is 50.

### `export`

```bash
library.py export [--query QUERY] [--id ARXIV_ID]... [--out FILE]
```

With `--out`, choose a new filename. The library creates a private file (0600) and refuses to overwrite existing files or symbolic links.

Exports saved papers as a numbered Markdown citation list. Without filters, all
saved papers are exported newest-first. `--query` applies the same offline
search as `search`; `--id` restricts export to specific saved IDs and is
repeatable. If both are given, both filters apply. `--out` writes the Markdown
to a file; otherwise it is written to stdout. An unknown `--id` exits with
status 2.

Example output:

```markdown
# Citations

1. Ashish Vaswani, Noam Shazeer, Niki Parmar, Jakob Uszkoreit, Llion Jones, Aidan N. Gomez, Łukasz Kaiser, Illia Polosukhin (2017). *Attention Is All You Need*. arXiv:1706.03762. *NeurIPS 2017*. <https://arxiv.org/abs/1706.03762>. DOI: <https://doi.org/10.48550/arXiv.1706.03762>.
```

## Network, privacy, and exit codes

- Remote calls are opt-in via `--online`. `save` refuses to run without it;
  offline search/list/export never make a network request.
- Requests go only to `https://export.arxiv.org/api/query` and fetch Atom
  metadata. There is no PDF download, no attachment download, no retry loop,
  and no automated bulk saving.
- `--timeout` accepts a positive finite number of seconds and is passed to the
  HTTP request. Invalid timeouts are rejected before any request is made.
- Exit status is `0` on success, `1` for network/database/operational errors,
  and `2` for invalid options or input.

## Tests

The tests are offline and use the Atom fixture in `fixtures/arxiv_feed.xml`.
Online paths use a mocked `urlopen`, so the suite never contacts arXiv.

```bash
python3 -m unittest discover -s scripts/research/library -p 'test_*.py'
# or
python3 scripts/research/library/test_library.py
```
