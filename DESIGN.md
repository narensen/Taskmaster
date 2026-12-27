# Taskmaster design

Every bot lives on its own small island in open air. The person looks at the island and talks to the bot on a solid sheet of paper beside it. This covers `web/src/next`; the older screens under `/runs`, `/studio` and the like keep `web/src/styles.css` until they are replaced.

## The world

- One WebGL canvas (`web/src/next/world/engine.ts`), loaded after the page. It moves between the room and the talk view and is never made twice.
- An island shows only true things. The bot at the desk with a lit screen is working. The turning exclamation mark means it needs the person. Closed eyes mean asleep or stopped. Lanterns along the front edge are today's jobs, midnight on the left and midnight on the right: lit when done, pale when promised, red when failed. The sun or moon stands where the clock says.
- Everything in the world also exists as words or buttons on the page: the day line, the status, the list. The canvas is hidden from screen readers.
- Bots are toy vinyl: round, solid, one saved colour with a darker and a lighter tone. Their outlines live in `world/parts.ts` and match the flat drawings in `ui/characters.tsx`. Change both together.
- Islands are painted clay, one mesh each. A bot's id decides where things grow, so its island is always the same.

## Colour

- `world/sky.ts` makes the air and the paper from the bot's own colour, in light and dark. At night every colour leans to indigo. Do not hand-pick a background.
- Text sits on `--paper`, or on the air in the list and the day line. It never sits on the 3D picture.
- The bot's colour marks the main action, the current choice and the day. Danger keeps its own red.

## Type

Gabarito for names, page titles and greetings. Geist for everything else, at 15px, with tabular numbers for times. Ubuntu Mono for code only.

## Surfaces

Sheets have a 24px radius and `--lift`. Rows and small panels have 14px, controls 10px. A surface has a shadow or a border, not both, except a menu over paper. The main button has a soft moulded face (`--key-face`) and goes down when pressed.

## Motion

- One big move: opening a bot flies the camera to its island, the sheet swings in and the bot lands. It takes under a second and can be interrupted by picking another bot.
- Everything else is 140 to 220 ms and says something changed.
- Reduced motion shows each pose already reached, with no flights.

## Cost

- At rest the world draws 30 times a second, only the island in view and the three ahead. After 45 seconds without input, or in a window without focus, it stops unless a bot is working.
- At most 2.4 million pixels. A machine that cannot keep up gets fewer pixels, then a still picture. A machine without a graphics card gets the flat drawing and never downloads the 3D code. Settings, Appearance, 3D islands turns it off.
- Bots in lists are stills taken once, so lists cost nothing to scroll.
- `python3 bench/fps/run.py` measures it in the desktop's own web view. Keep `rest` near the screen's rate and `fly` above 120.
