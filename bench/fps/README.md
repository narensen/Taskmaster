# Frames a second

`npm run build --prefix web && python3 bench/fps/run.py` plays the built app in WebKitGTK, the desktop's own web view, at 2560x1440 and 200 Hz on a hidden screen, with 120 long turns and four bots streaming at once. It needs gnome-shell, python3-gi and cc. A run takes about 45 s, and runs wait for each other.

A frame has 5 ms. Read `fps`, `p95`, `worst` and `cpu` (the web process's share of one core) for each scene.

`--cpu` paints on the processor, as the app does after its web view crashed. `--cap60` leaves out the app's vblank stand-in and shows WebKit's own 60 Hz timer.

| 26 Dec 2026 | fps before | fps after | p95 after | cpu before | cpu after |
| --- | --- | --- | --- | --- | --- |
| idle | 200 | 200 | 5 | 23 | 18 |
| scroll | 119 | 127-140 | 13 | 105 | 97 |
| type | 180 | 195 | 7 | 60 | 35 |
| stream | 112 | 183-186 | 10 | 110 | 72 |
| stream+scroll | 88 | 124-133 | 11 | 115 | 90 |
| talk, with a voice | 114 | 132-140 | 9 | 117 | 107 |

A repaint of this size takes 7 to 8 ms in the web view, whatever is drawn, so scenes that repaint every frame stop near 130. What only the compositor moves runs at 200. Before `vblank.rs` every scene ran at 62 or less.
