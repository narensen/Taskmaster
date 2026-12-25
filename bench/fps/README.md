# Frames a second

`npm run build --prefix web && python3 bench/fps/run.py` plays the built app in WebKitGTK, the desktop's own web view, at 2560x1440 and 200 Hz on a hidden screen, with 120 long turns and four bots streaming at once. It needs gnome-shell, python3-gi and cc. A run takes about 45 s, and runs wait for each other.

A frame has 5 ms. Read `fps`, `p95`, `worst` and `cpu` (the web process's share of one core) for each scene.

`--cpu` paints on the processor, as the app does after its web view crashed. `--cap60` leaves out the app's vblank stand-in and shows WebKit's own 60 Hz timer.

| Baseline, 26 Dec 2026 | fps | p50 | p95 | worst | cpu |
| --- | --- | --- | --- | --- | --- |
| idle | 200 | 5 | 5 | 7 | 20 |
| scroll | 133 | 7 | 11 | 49 | 110 |
| type | 181 | 5 | 10 | 23 | 56 |
| stream | 134 | 7 | 11 | 50 | 115 |
| stream+scroll | 115 | 8 | 16 | 26 | 119 |
| talk | 141 | 7 | 9 | 21 | 113 |

Before that day every scene ran at 62 or less.
