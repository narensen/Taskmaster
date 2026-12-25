# Frames a second

`npm run build --prefix web && python3 bench/fps/run.py` plays the built app in WebKitGTK, the desktop's own web view, at 2560x1440 and 200 Hz on a hidden screen, with 120 long turns and four bots streaming at once. It needs gnome-shell, python3-gi and cc. A run takes about 45 s, and runs wait for each other.

A frame has 5 ms. Read `fps`, `p95`, `worst` and `cpu` (the web process's share of one core) for each scene.

| Baseline, 26 Dec 2026 | fps | p50 | p95 | worst | cpu |
| --- | --- | --- | --- | --- | --- |
| idle | 200 | 5 | 6 | 6 | 22 |
| scroll | 100 | 9 | 16 | 39 | 126 |
| type | 177 | 5 | 10 | 24 | 88 |
| stream | 117 | 8 | 14 | 43 | 134 |
| stream+scroll | 102 | 9 | 19 | 25 | 139 |
| talk | 112 | 9 | 10 | 24 | 124 |
