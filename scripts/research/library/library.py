#!/usr/bin/env python3
"""Offline-first local arXiv paper library using only the Python standard library.

Remote calls are opt-in: they happen only when --online is passed. The tool only
requests metadata from the arXiv Atom API, with an explicit timeout, and never
downloads PDFs or other paper files. Saved metadata lives in a private SQLite
file (0600) under the Taskmaster data directory, or at an explicit --db path.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import json
import math
import os
import re
import sqlite3
import stat
import sys
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence

SCHEMA_VERSION = 1
ARXIV_API_URL = "https://export.arxiv.org/api/query"
USER_AGENT = "taskmaster-research-library/1.0 (metadata-only CLI)"
DEFAULT_TIMEOUT = 20.0
MAX_FEED_BYTES = 8 * 1024 * 1024
DEFAULT_ONLINE_LIMIT = 10
DEFAULT_OFFLINE_LIMIT = 20
DEFAULT_LIST_LIMIT = 50
MAX_ONLINE_LIMIT = 100
MAX_SAVE_IDS = 100

ATOM = "{http://www.w3.org/2005/Atom}"
ARXIV = "{http://arxiv.org/schemas/atom}"

_NEW_ID_RE = re.compile(r"^(\d{4}\.\d{4,5})(?:v(\d+))?$")
_OLD_ID_RE = re.compile(r"^([a-z][a-z0-9-]*(?:\.[a-z0-9-]+)?/\d{7})(?:v(\d+))?$")
_MARKDOWN_ESCAPE_RE = re.compile(r"([\\`*_{}\[\]<>])")


class LibraryError(Exception):
    """A user-facing library or network error."""


class UsageError(LibraryError):
    """A user-facing invocation or input error."""


@dataclass(frozen=True)
class Paper:
    arxiv_id: str
    version: str | None
    title: str
    authors: tuple[str, ...]
    summary: str
    published: str | None
    updated: str | None
    primary_category: str | None
    categories: tuple[str, ...]
    doi: str | None
    journal_ref: str | None
    comment: str | None
    abs_url: str


def utc_now() -> str:
    return (
        _dt.datetime.now(_dt.timezone.utc)
        .isoformat(timespec="milliseconds")
        .replace("+00:00", "Z")
    )


def positive_int(value: str) -> int:
    try:
        parsed = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"expected an integer, got {value!r}") from exc
    if parsed < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return parsed


def positive_float(value: str) -> float:
    try:
        parsed = float(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"expected a number, got {value!r}") from exc
    if not math.isfinite(parsed) or parsed <= 0:
        raise argparse.ArgumentTypeError("must be greater than 0")
    return parsed


def default_db_path() -> Path:
    data_home = os.environ.get("XDG_DATA_HOME", "").strip()
    base = Path(data_home).expanduser() if data_home else Path.home() / ".local" / "share"
    return base / "taskmaster" / "research-library.sqlite3"


def parse_arxiv_id(raw: str) -> tuple[str, str | None]:
    """Return (canonical_id, version) from an ID, arXiv URL, or PDF URL.

    Canonical IDs are lowercase and exclude the version suffix so versions of
    the same paper deduplicate to one library entry.
    """
    value = raw.strip()
    if not value:
        raise ValueError("arXiv ID is empty")

    if re.match(r"^https?://", value, flags=re.IGNORECASE):
        parsed = urllib.parse.urlsplit(value)
        host = (parsed.hostname or "").lower()
        if host not in {"arxiv.org", "www.arxiv.org", "export.arxiv.org"}:
            raise ValueError(f"not an arXiv URL: {raw!r}")
        path = parsed.path.strip("/")
        lower_path = path.lower()
        if lower_path.startswith("abs/"):
            value = path[4:]
        elif lower_path.startswith("pdf/"):
            value = path[4:]
            if value.lower().endswith(".pdf"):
                value = value[:-4]
        else:
            raise ValueError(f"not an arXiv abstract or PDF URL: {raw!r}")
    else:
        value = re.sub(r"^arxiv:\s*", "", value, flags=re.IGNORECASE)
        value = value.strip().strip("/")

    value = value.lower()
    match = _NEW_ID_RE.fullmatch(value) or _OLD_ID_RE.fullmatch(value)
    if not match:
        raise ValueError(f"invalid arXiv ID: {raw!r}")
    version = f"v{match.group(2)}" if match.group(2) else None
    return match.group(1), version


def normalize_arxiv_id(raw: str) -> str:
    return parse_arxiv_id(raw)[0]


def _normalize_ids(raw_ids: Sequence[str]) -> list[str]:
    normalized: list[str] = []
    invalid: list[str] = []
    for raw in raw_ids:
        try:
            arxiv_id = normalize_arxiv_id(raw)
        except ValueError as exc:
            invalid.append(str(exc))
        else:
            if arxiv_id not in normalized:
                normalized.append(arxiv_id)
    if invalid:
        raise UsageError("invalid arXiv ID(s): " + "; ".join(invalid))
    return normalized


def _clean_text(value: str | None) -> str:
    return " ".join((value or "").split())


def _element_text(parent: ET.Element, tag: str) -> str | None:
    element = parent.find(tag)
    if element is None:
        return None
    text = _clean_text("".join(element.itertext()))
    return text or None


def parse_arxiv_feed(data: bytes | str) -> list[Paper]:
    try:
        root = ET.fromstring(data)
    except ET.ParseError as exc:
        raise LibraryError(f"invalid arXiv Atom response: {exc}") from exc

    if root.tag != ATOM + "feed":
        raise LibraryError("arXiv response is not an Atom feed")

    papers: list[Paper] = []
    for entry in root.findall(ATOM + "entry"):
        raw_id = _element_text(entry, ATOM + "id") or ""
        title = _element_text(entry, ATOM + "title") or ""
        summary = _element_text(entry, ATOM + "summary") or ""

        if "/api/errors" in raw_id:
            detail = " ".join(part for part in (title, summary) if part)
            raise LibraryError(
                f"arXiv API returned an error: {detail or 'unknown error'}"
            )
        if not raw_id:
            raise LibraryError("arXiv feed entry is missing an id")
        try:
            arxiv_id, version = parse_arxiv_id(raw_id)
        except ValueError as exc:
            raise LibraryError(f"invalid arXiv id in feed: {raw_id!r}") from exc
        if not title:
            raise LibraryError(f"arXiv feed entry {arxiv_id} is missing a title")

        authors = tuple(
            name
            for author in entry.findall(ATOM + "author")
            if (name := _element_text(author, ATOM + "name"))
        )

        categories: list[str] = []
        for category in entry.findall(ATOM + "category"):
            term = _clean_text(category.attrib.get("term", ""))
            if term and term not in categories:
                categories.append(term)
        primary_element = entry.find(ARXIV + "primary_category")
        primary = None
        if primary_element is not None:
            primary = _clean_text(primary_element.attrib.get("term", "")) or None
        if primary and primary not in categories:
            categories.insert(0, primary)

        papers.append(
            Paper(
                arxiv_id=arxiv_id,
                version=version,
                title=title,
                authors=authors,
                summary=summary,
                published=_element_text(entry, ATOM + "published"),
                updated=_element_text(entry, ATOM + "updated"),
                primary_category=primary,
                categories=tuple(categories),
                doi=_element_text(entry, ARXIV + "doi"),
                journal_ref=_element_text(entry, ARXIV + "journal_ref"),
                comment=_element_text(entry, ARXIV + "comment"),
                abs_url=f"https://arxiv.org/abs/{arxiv_id}",
            )
        )
    return papers


def fetch_arxiv(params: dict[str, str], timeout: float) -> list[Paper]:
    """Make one explicit arXiv Atom API request with a bounded timeout."""
    url = f"{ARXIV_API_URL}?{urllib.parse.urlencode(params)}"
    request = urllib.request.Request(
        url,
        headers={"User-Agent": USER_AGENT, "Accept": "application/atom+xml"},
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            data = response.read(MAX_FEED_BYTES + 1)
    except urllib.error.HTTPError as exc:
        raise LibraryError(
            f"arXiv API request failed with HTTP {exc.code}"
        ) from exc
    except urllib.error.URLError as exc:
        reason = exc.reason
        if isinstance(reason, TimeoutError) or "timed out" in str(reason).lower():
            raise LibraryError(
                f"arXiv API request timed out after {timeout:g}s"
            ) from exc
        raise LibraryError(f"could not reach arXiv API: {reason}") from exc
    except TimeoutError as exc:
        raise LibraryError(f"arXiv API request timed out after {timeout:g}s") from exc
    except OSError as exc:
        raise LibraryError(f"arXiv API request failed: {exc}") from exc

    if len(data) > MAX_FEED_BYTES:
        raise LibraryError(
            f"arXiv API response exceeds {MAX_FEED_BYTES} bytes; refusing to parse"
        )
    return parse_arxiv_feed(data)


def search_online(
    query: str,
    *,
    limit: int,
    timeout: float,
    raw_query: bool,
) -> list[Paper]:
    if limit > MAX_ONLINE_LIMIT:
        raise UsageError(f"online --limit must be between 1 and {MAX_ONLINE_LIMIT}")
    if raw_query:
        search_query = query
    else:
        escaped = query.replace("\\", "\\\\").replace('"', '\\"')
        search_query = f'all:"{escaped}"'
    params = {
        "search_query": search_query,
        "start": "0",
        "max_results": str(limit),
        "sortBy": "relevance",
        "sortOrder": "descending",
    }
    return fetch_arxiv(params, timeout)


def _prepare_db_file(path: Path) -> None:
    try:
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    except OSError as exc:
        raise LibraryError(f"could not create library directory {path.parent}: {exc}") from exc

    if path.is_symlink():
        raise LibraryError(f"refusing symbolic link library path: {path}")
    try:
        if not path.exists():
            fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            os.close(fd)
        else:
            info = path.stat()
            if not stat.S_ISREG(info.st_mode):
                raise LibraryError(f"library path is not a regular file: {path}")
            os.chmod(path, 0o600)
    except FileExistsError:
        if path.is_symlink() or not path.is_file():
            raise LibraryError(f"library path is not a regular file: {path}")
        os.chmod(path, 0o600)
    except OSError as exc:
        raise LibraryError(f"could not prepare library database {path}: {exc}") from exc


def _initialize_schema(conn: sqlite3.Connection) -> None:
    version = conn.execute("PRAGMA user_version").fetchone()[0]
    tables = {
        row[0]
        for row in conn.execute(
            "SELECT name FROM sqlite_master "
            "WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
        )
    }
    if version == 0:
        if tables and "papers" not in tables:
            raise LibraryError("database is not a research library")
        with conn:
            conn.execute(
                """
                CREATE TABLE papers (
                    arxiv_id TEXT PRIMARY KEY,
                    version TEXT,
                    title TEXT NOT NULL,
                    authors TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    published TEXT,
                    updated TEXT,
                    primary_category TEXT,
                    categories TEXT NOT NULL,
                    doi TEXT,
                    journal_ref TEXT,
                    comment TEXT,
                    abs_url TEXT NOT NULL,
                    saved_at TEXT NOT NULL
                )
                """
            )
            conn.execute(
                "CREATE INDEX idx_papers_published ON papers(published)"
            )
            conn.execute(f"PRAGMA user_version = {SCHEMA_VERSION}")
    elif version != SCHEMA_VERSION:
        raise LibraryError(
            f"unsupported library schema version {version}; expected {SCHEMA_VERSION}"
        )
    elif "papers" not in tables:
        raise LibraryError("library database is missing the papers table")


def open_library(path: Path) -> sqlite3.Connection:
    _prepare_db_file(path)
    conn: sqlite3.Connection | None = None
    try:
        conn = sqlite3.connect(str(path))
        conn.row_factory = sqlite3.Row
        _initialize_schema(conn)
        os.chmod(path, 0o600)
    except LibraryError:
        if conn is not None:
            conn.close()
        raise
    except (sqlite3.Error, OSError) as exc:
        if conn is not None:
            conn.close()
        raise LibraryError(f"could not open library database {path}: {exc}") from exc
    return conn


def save_papers(
    conn: sqlite3.Connection, papers: Sequence[Paper]
) -> tuple[list[Paper], list[Paper]]:
    """Insert or update papers, deduplicating by canonical arXiv ID."""
    unique: dict[str, Paper] = {}
    for paper in papers:
        unique[paper.arxiv_id] = paper

    new: list[Paper] = []
    updated: list[Paper] = []
    saved_at = utc_now()
    try:
        with conn:
            for paper in unique.values():
                exists = (
                    conn.execute(
                        "SELECT 1 FROM papers WHERE arxiv_id = ?", (paper.arxiv_id,)
                    ).fetchone()
                    is not None
                )
                values = (
                    paper.version,
                    paper.title,
                    json.dumps(list(paper.authors), ensure_ascii=False),
                    paper.summary,
                    paper.published,
                    paper.updated,
                    paper.primary_category,
                    json.dumps(list(paper.categories), ensure_ascii=False),
                    paper.doi,
                    paper.journal_ref,
                    paper.comment,
                    paper.abs_url,
                    saved_at,
                )
                if exists:
                    conn.execute(
                        """
                        UPDATE papers SET
                            version = ?, title = ?, authors = ?, summary = ?,
                            published = ?, updated = ?, primary_category = ?,
                            categories = ?, doi = ?, journal_ref = ?, comment = ?,
                            abs_url = ?, saved_at = ?
                        WHERE arxiv_id = ?
                        """,
                        (*values, paper.arxiv_id),
                    )
                    updated.append(paper)
                else:
                    conn.execute(
                        """
                        INSERT INTO papers (
                            arxiv_id, version, title, authors, summary, published,
                            updated, primary_category, categories, doi, journal_ref,
                            comment, abs_url, saved_at
                        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (paper.arxiv_id, *values),
                    )
                    new.append(paper)
    except sqlite3.Error as exc:
        raise LibraryError(f"could not save papers: {exc}") from exc
    return new, updated


def _row_to_paper(row: sqlite3.Row) -> Paper:
    try:
        authors = tuple(json.loads(row["authors"]))
        categories = tuple(json.loads(row["categories"]))
    except (TypeError, ValueError) as exc:
        raise LibraryError(f"invalid metadata for paper {row['arxiv_id']}: {exc}") from exc
    return Paper(
        arxiv_id=row["arxiv_id"],
        version=row["version"],
        title=row["title"],
        authors=authors,
        summary=row["summary"],
        published=row["published"],
        updated=row["updated"],
        primary_category=row["primary_category"],
        categories=categories,
        doi=row["doi"],
        journal_ref=row["journal_ref"],
        comment=row["comment"],
        abs_url=row["abs_url"],
    )


_HAYSTACK = (
    "(title || ' ' || summary || ' ' || authors || ' ' || arxiv_id || ' ' || "
    "categories || ' ' || COALESCE(primary_category, '') || ' ' || "
    "COALESCE(doi, '') || ' ' || COALESCE(journal_ref, '') || ' ' || "
    "COALESCE(comment, ''))"
)


def _search_clause(query: str) -> tuple[str, list[str]]:
    clauses: list[str] = []
    params: list[str] = []
    for term in query.split():
        escaped = term.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")
        clauses.append(f"{_HAYSTACK} LIKE ? ESCAPE '\\'")
        params.append(f"%{escaped}%")
    return " AND ".join(clauses), params


def _query_papers(
    conn: sqlite3.Connection,
    *,
    conditions: Sequence[str] = (),
    params: Sequence[str] = (),
    limit: int | None = None,
) -> list[Paper]:
    sql = "SELECT * FROM papers"
    if conditions:
        sql += " WHERE " + " AND ".join(conditions)
    sql += " ORDER BY (published IS NULL), published DESC, arxiv_id ASC"
    query_params: list[str | int] = list(params)
    if limit is not None:
        sql += " LIMIT ?"
        query_params.append(limit)
    try:
        rows = conn.execute(sql, query_params).fetchall()
    except sqlite3.Error as exc:
        raise LibraryError(f"library query failed: {exc}") from exc
    return [_row_to_paper(row) for row in rows]


def search_papers(
    conn: sqlite3.Connection, query: str, limit: int
) -> list[Paper]:
    where, params = _search_clause(query)
    return _query_papers(
        conn,
        conditions=(where,) if where else (),
        params=params,
        limit=limit,
    )


def list_papers(conn: sqlite3.Connection, limit: int) -> list[Paper]:
    return _query_papers(conn, limit=limit)


def export_papers(
    conn: sqlite3.Connection,
    *,
    ids: Sequence[str],
    query: str,
) -> list[Paper]:
    conditions: list[str] = []
    params: list[str] = []

    if ids:
        placeholders = ", ".join("?" for _ in ids)
        try:
            found_rows = conn.execute(
                f"SELECT arxiv_id FROM papers WHERE arxiv_id IN ({placeholders})",
                list(ids),
            ).fetchall()
        except sqlite3.Error as exc:
            raise LibraryError(f"library query failed: {exc}") from exc
        found = {row["arxiv_id"] for row in found_rows}
        missing = [arxiv_id for arxiv_id in ids if arxiv_id not in found]
        if missing:
            raise UsageError("paper(s) not in library: " + ", ".join(missing))
        conditions.append(f"arxiv_id IN ({placeholders})")
        params.extend(ids)

    if query:
        where, query_params = _search_clause(query)
        if where:
            conditions.append(f"({where})")
            params.extend(query_params)

    return _query_papers(conn, conditions=conditions, params=params)


def _format_date(value: str | None) -> str:
    if not value:
        return "n.d."
    return value[:10]


def _short_authors(authors: Sequence[str], limit: int = 6) -> str:
    if not authors:
        return "Unknown authors"
    text = ", ".join(authors[:limit])
    if len(authors) > limit:
        text += " et al."
    return text


def _abstract_snippet(summary: str, limit: int = 280) -> str:
    if len(summary) <= limit:
        return summary
    return summary[: limit - 3].rstrip() + "..."


def render_paper_list(papers: Sequence[Paper], *, show_abstract: bool) -> str:
    lines: list[str] = []
    for index, paper in enumerate(papers, start=1):
        if index > 1:
            lines.append("")
        lines.append(f"{index}. {paper.title}")
        meta = f"   arXiv:{paper.arxiv_id}{paper.version or ''} | {_format_date(paper.published)}"
        if paper.categories:
            meta += " | " + ", ".join(paper.categories)
        lines.append(meta)
        lines.append(f"   Authors: {_short_authors(paper.authors)}")
        if show_abstract and paper.summary:
            lines.append(f"   Abstract: {_abstract_snippet(paper.summary)}")
    return "\n".join(lines)


def _markdown_text(value: str) -> str:
    text = _clean_text(value)
    return _MARKDOWN_ESCAPE_RE.sub(r"\\\1", text)


def render_citations(
    papers: Sequence[Paper], *, empty_message: str = "No saved papers."
) -> str:
    lines: list[str] = ["# Citations", ""]
    if not papers:
        lines.append(empty_message)
        return "\n".join(lines) + "\n"

    for index, paper in enumerate(papers, start=1):
        if paper.authors:
            authors = ", ".join(_markdown_text(author) for author in paper.authors)
        else:
            authors = "Unknown authors"
        year = paper.published[:4] if paper.published and len(paper.published) >= 4 else "n.d."
        title = _markdown_text(paper.title)
        line = f"{index}. {authors} ({year}). *{title}*. arXiv:{paper.arxiv_id}."
        if paper.journal_ref:
            line += f" *{_markdown_text(paper.journal_ref)}*."
        line += f" <{paper.abs_url}>."
        if paper.doi:
            doi_url = "https://doi.org/" + urllib.parse.quote(
                paper.doi, safe="/:;().-_"
            )
            line += f" DOI: <{doi_url}>."
        lines.append(line)
    return "\n".join(lines) + "\n"


def _db_path_argument(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--db",
        metavar="PATH",
        help=f"SQLite library path (default: {default_db_path()})",
    )


def _resolve_db_path(raw: str | None) -> Path:
    return Path(raw).expanduser() if raw else default_db_path()


def _cmd_search(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="library.py search",
        description=(
            "Search saved papers offline by default. Pass --online to explicitly "
            "query the arXiv API (metadata only; results are not saved)."
        ),
    )
    parser.add_argument(
        "--online",
        action="store_true",
        help="Allow one arXiv API request (opt-in; nothing is saved)",
    )
    parser.add_argument(
        "--limit",
        type=positive_int,
        default=None,
        metavar="N",
        help="Maximum results (default: 20 offline, 10 online)",
    )
    parser.add_argument(
        "--timeout",
        type=positive_float,
        default=DEFAULT_TIMEOUT,
        metavar="SECONDS",
        help=f"Online request timeout in seconds (default: {DEFAULT_TIMEOUT:g})",
    )
    parser.add_argument(
        "--raw-query",
        action="store_true",
        help="With --online, send QUERY verbatim as arXiv search_query syntax",
    )
    _db_path_argument(parser)
    parser.add_argument("query", nargs="+", metavar="QUERY")
    args = parser.parse_args(argv)

    query = " ".join(args.query).strip()
    if not query:
        raise UsageError("search query is empty")
    if args.raw_query and not args.online:
        raise UsageError("--raw-query requires --online")

    if args.online:
        limit = args.limit if args.limit is not None else DEFAULT_ONLINE_LIMIT
        papers = search_online(
            query,
            limit=limit,
            timeout=args.timeout,
            raw_query=args.raw_query,
        )
        if not papers:
            print(f"No papers matched {query!r} on arXiv.")
            return 0
        print(render_paper_list(papers, show_abstract=True))
        print()
        print("Nothing was saved. To keep selected papers, run:")
        print("  library.py save --online <arxiv-id> [...]")
        return 0

    limit = args.limit if args.limit is not None else DEFAULT_OFFLINE_LIMIT
    db_path = _resolve_db_path(args.db)
    conn = open_library(db_path)
    try:
        papers = search_papers(conn, query, limit)
    finally:
        conn.close()
    if not papers:
        print(f"No saved papers matched {query!r}.")
        return 0
    print(render_paper_list(papers, show_abstract=True))
    return 0


def _cmd_save(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="library.py save",
        description=(
            "Fetch metadata for explicitly selected arXiv IDs and save/update them "
            "in the private local library. Requires --online."
        ),
    )
    parser.add_argument(
        "--online",
        action="store_true",
        help="Required. Allow one arXiv API metadata request",
    )
    parser.add_argument(
        "--timeout",
        type=positive_float,
        default=DEFAULT_TIMEOUT,
        metavar="SECONDS",
        help=f"Online request timeout in seconds (default: {DEFAULT_TIMEOUT:g})",
    )
    _db_path_argument(parser)
    parser.add_argument("ids", nargs="+", metavar="ARXIV_ID")
    args = parser.parse_args(argv)

    if not args.online:
        raise UsageError(
            "save fetches metadata from arXiv; pass --online to allow the request"
        )
    ids = _normalize_ids(args.ids)
    if len(ids) > MAX_SAVE_IDS:
        raise UsageError(
            f"save supports at most {MAX_SAVE_IDS} unique IDs per request"
        )

    papers = fetch_arxiv(
        {"id_list": ",".join(ids), "max_results": str(len(ids))},
        args.timeout,
    )
    by_id: dict[str, Paper] = {}
    for paper in papers:
        by_id[paper.arxiv_id] = paper
    missing = [arxiv_id for arxiv_id in ids if arxiv_id not in by_id]
    if missing:
        raise LibraryError(
            "arXiv returned no metadata for: " + ", ".join(missing)
        )
    selected = [by_id[arxiv_id] for arxiv_id in ids]

    db_path = _resolve_db_path(args.db)
    conn = open_library(db_path)
    try:
        new, updated = save_papers(conn, selected)
    finally:
        conn.close()

    print(
        f"Saved {len(new)} new, {len(updated)} updated "
        f"({len(new) + len(updated)} selected)."
    )
    for status, items in (("new", new), ("updated", updated)):
        for paper in items:
            print(f"  {status:<7} arXiv:{paper.arxiv_id}  {paper.title}")
    return 0


def _cmd_list(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="library.py list",
        description="List saved papers without making any network request.",
    )
    parser.add_argument(
        "--limit",
        type=positive_int,
        default=DEFAULT_LIST_LIMIT,
        metavar="N",
        help=f"Maximum papers to show (default: {DEFAULT_LIST_LIMIT})",
    )
    _db_path_argument(parser)
    args = parser.parse_args(argv)

    conn = open_library(_resolve_db_path(args.db))
    try:
        papers = list_papers(conn, args.limit)
    finally:
        conn.close()
    if not papers:
        print("No saved papers.")
        return 0
    print(render_paper_list(papers, show_abstract=False))
    return 0


def _cmd_export(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="library.py export",
        description="Export saved papers as Markdown citations (offline).",
    )
    parser.add_argument(
        "--query",
        metavar="QUERY",
        help="Only export papers matching these offline search terms",
    )
    parser.add_argument(
        "--id",
        dest="ids",
        action="append",
        default=[],
        metavar="ARXIV_ID",
        help="Only export this saved arXiv ID; repeatable",
    )
    parser.add_argument(
        "--out",
        metavar="FILE",
        help="Write Markdown to a new private FILE instead of stdout",
    )
    _db_path_argument(parser)
    args = parser.parse_args(argv)

    query = (args.query or "").strip()
    ids = _normalize_ids(args.ids) if args.ids else []
    conn = open_library(_resolve_db_path(args.db))
    try:
        papers = export_papers(conn, ids=ids, query=query)
    finally:
        conn.close()

    empty_message = (
        "No saved papers." if not ids and not query else "No matching saved papers."
    )
    markdown = render_citations(papers, empty_message=empty_message)
    if args.out:
        out_path = Path(args.out).expanduser()
        try:
            fd = os.open(out_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as output:
                output.write(markdown)
        except FileExistsError as exc:
            raise LibraryError(f"refusing to overwrite existing file: {out_path}") from exc
        except OSError as exc:
            raise LibraryError(
                f"could not write citations to {out_path}: {exc}"
            ) from exc
        print(f"Citations: {out_path}")
    else:
        sys.stdout.write(markdown)
    return 0


TOP_HELP = """usage: library.py <command> [options]

Local arXiv paper library (Python standard library only). Metadata only; no PDFs
are downloaded and no remote request is made unless --online is passed.

commands:
  search   Search saved papers offline, or arXiv with --online
  save     Fetch explicit arXiv IDs with --online and save them locally
  list     List saved papers
  export   Export saved citations as Markdown

Run 'library.py <command> --help' for details.
"""


def main(argv: Sequence[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    if not raw_argv:
        print(TOP_HELP, file=sys.stderr)
        return 2
    command = raw_argv[0]
    if command in ("-h", "--help"):
        print(TOP_HELP)
        return 0
    handlers = {
        "search": _cmd_search,
        "save": _cmd_save,
        "list": _cmd_list,
        "export": _cmd_export,
    }
    handler = handlers.get(command)
    if handler is None:
        print(f"error: unknown command: {command}\n\n{TOP_HELP}", file=sys.stderr)
        return 2
    try:
        return handler(raw_argv[1:])
    except UsageError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    except (LibraryError, OSError, sqlite3.Error) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Interrupted.", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
