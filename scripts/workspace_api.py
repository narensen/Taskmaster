"""JSON adapter appended to a trusted, embedded Taskmaster tool by the daemon."""
import dataclasses
import tempfile


def research(req):
    action = req.get("action")
    query = req.get("query", "").strip()
    raw = req.get("ids", [])
    if not isinstance(raw, list) or len(raw) > MAX_SAVE_IDS or len(query) > 500:
        raise ValueError
    ids = _normalize_ids(raw) if raw else []
    online = req.get("online") is True
    if action == "search" and online and query:
        papers = search_online(query, limit=20, timeout=20, raw_query=False)
    else:
        if action == "save":
            if not online or not ids:
                raise ValueError
            results = fetch_arxiv({"id_list": ",".join(ids), "max_results": str(len(ids))}, 20)
            found = {p.arxiv_id: p for p in results}
            papers = [found[key] for key in ids]
        db = open_library(default_db_path())
        try:
            if action == "save":
                save_papers(db, papers)
            elif action == "list":
                papers = list_papers(db, 100)
            elif action == "search":
                papers = search_papers(db, query, 100)
            elif action == "export":
                return {"papers": [], "markdown": render_citations(export_papers(db, ids=ids, query=query))}
            else:
                raise ValueError
        finally:
            db.close()
    return {"papers": [dataclasses.asdict(p) for p in papers]}


def handoff(req, project):
    config = Path.home() / ".taskmaster" / "handoff-targets.json"
    entries = json.loads(config.read_text()) if config.exists() else []
    targets = {}
    for entry in entries:
        if not Path(entry["project"]).is_absolute() or Path(entry["project"]).resolve() != project.resolve():
            continue
        name = entry["name"]
        if not name or name in targets:
            raise ValueError
        targets[name] = {
            "host": validate_host_alias(entry["host"]),
            "script": validate_remote_path(entry["script"], "script"),
            "destination": validate_remote_path(entry["destination"], "destination"),
        }
    if req.get("action") == "targets":
        return {"targets": [{"name": name, "host": t["host"], "destination": t["destination"]}
                            for name, t in targets.items()]}
    if req.get("action") != "transfer" or req.get("name") not in targets:
        raise ValueError
    root = run_git(["-C", str(project), "rev-parse", "--show-toplevel"])
    if root.returncode or Path(root.stdout.rstrip("\n")).resolve() != project.resolve():
        raise ValueError("Select the repository root before transferring")
    target = targets[req["name"]]
    with tempfile.TemporaryDirectory() as stage:
        manifest, package = export_package(str(project), str(Path(stage) / "package"))
        transfer_package(str(package), target["host"], target["script"], target["destination"])
        return {"commit": manifest["head"]["commit"], "destination": target["destination"]}


def dispatch(tool, project, req):
    if tool == "research":
        return research(req)
    if tool == "handoff":
        return handoff(req, project)
    if tool == "swarm":
        root = project / ".taskmaster" / "runs"
        if not root.is_dir() or not select_runs(root, None):
            return {"runs": [], "rows": []}
        return build_report(project=str(project))
    raise ValueError


if __name__ == "__main__":
    print(json.dumps(dispatch(sys.argv[1], Path(sys.argv[2]), json.load(sys.stdin)), allow_nan=False))
