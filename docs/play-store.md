# Google Play

`sh scripts/play.sh` builds and signs the bundle and uploads nothing. The store's texts, pictures and answers are kept outside the repository, in `~/Downloads/taskmaster-play`, because they name a person.

| Piece | Where it comes from |
| --- | --- |
| Bundle | `scripts/play.sh`, target API 36, `src/play` of the voice module |
| Upload key | `~/.config/taskmaster-play-key`, made once. Never the key of `scripts/android.sh` |
| Contact address, report address | `~/.config/taskmaster-play-key/play.env` |
| Privacy policy | `mobile/src/privacy.ts`, shown in the app. `CONTACT=… node scripts/play-page.mjs out.html` writes the web page |
| Screenshots, feature graphic | `web/scripts/play-shots.mjs`, with the sample computer only |
| What reviewers see | **Look around first**, `mobile/src/transport/demo.ts` |

What the Play build leaves out: the updater for the app and for its screens, installing packages, the calendar, drawing over other apps, storage access, and asking outright to skip battery saving.

What to change together: a new permission, a new kind of data or a new service needs `privacy.ts`, the Data safety form and the declarations in Play Console.

Since 2.15.0 the app can ring (`USE_FULL_SCREEN_INTENT`). Play Console asks for a declaration for it, and may leave the permission off on new installs, in which case a call shows as a banner. The 2.14.0 bundle does not have it.
