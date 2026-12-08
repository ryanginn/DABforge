# Looks made of a web page

Besides the looks built into DABforge, a slide can be drawn by a web page of your own: HTML, CSS
and JavaScript in a folder. DABforge hands the page what the slide shows, a browser without a
window draws it at 320x240 pixels and DABforge sends the picture like any other slide. A look is
added or changed by putting files into the folder; nothing is built and nothing restarts.

## The folder

```
looks/                       beside the config file, or `looks_dir = "/path"` at the top of it
  _fonts/                    written by DABforge: its fonts and fonts.css
  _lib/dabforge.js           written by DABforge: helpers to draw with (below)
  mylook/index.html          the look "mylook"
  mylook/background.png      anything the page uses, beside it
```

A look's name is its folder's name (letters, digits, `-` and `_`, not starting with `_`). It is
listed in the web UI with the `<title>` of the page and its `<meta name="description">`, before the
built-in looks; a look of the folder with the name of a built-in look takes its place. A station
gets it like any other look (`style = "mylook"` in its `[station.sls]`), a notice with
`look = "mylook"`.

## Examples

Six whole looks to start from, the simplest first, each explained line by line. Copy a folder
into yours, or make a new look from one in the web UI (Slides, Web pages, New).

| | |
|---|---|
| [1-text](looks/1-text/index.html) | the artist and the song in large letters on one colour: HTML and CSS, the texts put in by `render` |
| [2-cover](looks/2-cover/index.html) | the cover and the wide logo as pictures; a long name made smaller until it fits |
| [3-colours](looks/3-colours/index.html) | the ground in the colour of the cover or of the station (`slide.colours`) |
| [4-clock](looks/4-clock/index.html) | the station's name, the time and the next song, when there are |
| [5-notice](looks/5-notice/index.html) | notices only (songs are left to the built-in look): headline, big line, rows with their icons |
| [6-canvas](looks/6-canvas/index.html) | drawn on a canvas with the helpers below, the way the built-in looks draw |

## The page

The page defines `window.render(slide)`. It may be `async`; it draws, and returns `false` when it
has no slide of that kind (a look without notices, say), so that the built-in look draws that one.
When it is done (and its fonts and pictures are in) DABforge takes the picture. The page is loaded
anew for each slide, from the file, without network. A page that throws, or takes longer than
15 s, gets its slide drawn by the built-in look of the same name (or the first one), and the error
is in the log once a minute.

`slide` holds:

| Field | |
|---|---|
| `version` | 1 |
| `kind` | `"song"`, `"station"` (no song: a programme, ads; `title` is its line, may be empty) or `"notice"` |
| `width`, `height` | 320, 240 |
| `artist`, `title` | the song; `artist` empty: a title alone (a programme, a jingle) |
| `label`, `next_label`, `recent_label` | the "now playing", "next" and "earlier" words of the station |
| `station` | the station's name |
| `cover` | the cover of the song (a `data:` URL of a JPEG), or null |
| `logo`, `logo_wide`, `wordmark` | the station's square logo, wide logo (with transparency) and wordmark (`data:` URLs of PNGs), or null |
| `colours.from` | where the station wants the colours from: `"cover"`, `"logo"` or `"own"` |
| `colours.accent`, `colours.accent2` | the station's own colour and the colour of the song title (`"#rrggbb"`), or null |
| `colours.notice` | the colour of the notices, or null |
| `colours.cover`, `colours.logo` | the most vivid colour of the cover and of the logo, or null |
| `colours.label_from_cover` | the station wants the label in the cover's colour |
| `logo_at` | `""` (where the look has it), `"top"`, `"bottom"` or `"off"` |
| `station_tag`, `station_tag_top` | a word beside the wide logo (the name of a side channel), or as a pill at the top |
| `fonts.artist`, `fonts.song`, `fonts.label` | the fonts set at the station, `""` for the look's own |
| `next` | `{artist, title}` of the next song, when the playout tells it, or null |
| `clock` | `{time, date}` as they are to be shown, for looks with a clock, or null |
| `recent` | covers of the songs before (`data:` URLs), the latest first |
| `notice` | with `kind` `"notice"`: `{label, headline, line, big, footer, icon, rows: [{icon, text, note}]}` |
| `icons` | with `kind` `"notice"`: the icons a notice may name (`sms`, `phone`, `facebook`, `instagram`, `web`, `mail`), white on transparent, as `data:` URLs |

## The fonts

`_fonts/fonts.css` names each font of DABforge by its name: `montserrat-extrabold`,
`montserrat-medium`, `anton`, `jost-extrabold`, `oswald-bold`, `oswald-medium`, `poppins-bold`,
`poppins-medium`, `playfair-extrabold`, `playfair-medium`. Take it with
`<link rel="stylesheet" href="../_fonts/fonts.css">` and use them as `font-family: "anton"`. Fonts
of your own go beside the page with an `@font-face` of their own.

## The helpers

`<script src="../_lib/dabforge.js"></script>` gives `DF`, to draw on a `<canvas>` the way the
built-in looks draw: sizes in pixels per em, text on its baseline, text fitted into a width the
same way. Plain HTML and CSS work as well; the helpers are there for what CSS does not do, like
making a name as large as it fits on two lines.

| | |
|---|---|
| `DF.slide()` | the page's `<canvas>` made 320x240, its 2D context |
| `DF.font(set, fallback)` | the font a station's setting asks for, `fallback` when it sets none |
| `await DF.fonts(...names)` | waits for the fonts, before text is measured |
| `DF.fit(font, text, maxWidth, size, min, maxLines)` | `{lines, size}`: the text as large as it fits (from `size` down to `min`), on at most `maxLines` lines, broken where it parts by itself (`/`, `,`, `&`, `feat.`, `(`), else evenly; cut with "…" at `min` |
| `DF.width(font, size, text)`, `DF.ellipsize(font, size, text, maxWidth)` | measuring, cutting with "…" |
| `DF.text(ctx, font, size, x, baseline, text, colour)`, `DF.centred(…)` | text, from the left end or the middle of its baseline |
| `DF.spaced(ctx, font, size, x, baseline, text, colour, spacing)`, `DF.spacedWidth(…)` | letter-spaced text (labels in capitals) |
| `await DF.load(url)` | a picture (`slide.cover`, a file beside the page), or null |
| `DF.cover(img, w, h)` | the picture filling w x h, cut in the middle |
| `DF.blur(canvas, sigma)`, `DF.brightness(canvas, f)`, `DF.saturation(canvas, f)` | a blurred copy (the edges carry on), darker or lighter, more or less colour |
| `DF.tile(ctx, img, x, y, size, radius, shadow, border)` | a square picture with rounded corners, a soft shadow, a thin light ring |
| `DF.fitLogo(img, maxW, maxH)` | a logo cut to its visible part and made to fit |
| `DF.gradient(ctx, top, bottom)`, `DF.rect(…)`, `DF.roundRect(…)`, `DF.ellipse(…)`, `DF.shadow(…)` | shapes |
| `await DF.icon(ctx, slide, kind, x, y, size, colour)` | an icon of a notice in a colour |
| `DF.rgb("#rrggbb")`, `DF.css([r, g, b], alpha)`, `DF.readable(c)`, `DF.accentFill(c)`, `DF.shade(c, f)`, `DF.rgbToHls(c)`, `DF.hlsToRgb(h, l, s)` | colours as `[r, g, b]` |

## Trying a look

```sh
dabforge slide --looks ./looks --style mylook --logo logo.png --cover cover.jpg \
    --artist "An Artist" --title "A Song" -o slide.jpg
dabforge slide --looks ./looks --style mylook --station --title "The morning show" -o station.jpg
dabforge slide --looks ./looks --style notice:mylook --icon phone \
    --notice "label|headline|line|BIG LINE|footer" -o notice.jpg
```

The page also opens in a desktop browser: call `render({...})` in its console with a slide of
your own.

## Editing in the browser

The web UI edits the folder of looks itself: Slides, Web pages. On the left the looks and their
files, the folders the looks share and what DABforge writes (read only); in the middle the file,
with its colours and its undo; on the right the slide of a station as it would go on air, drawn
from the files as they stand in the editor, before anything is saved, with what the page wrote to
its console and an error with its file and line (a click opens it there). Under the slide, *What
the page gets* shows the `slide` the page was handed.

Save (Ctrl S) writes the file; the stations that show the look draw their next slide with it.
What a save replaces is kept in the folder's `.history` (the last 30 versions of each file, under
*Earlier versions*), what is taken away in its `.trash`. Only an admin saves, makes and takes away
looks. The slides of the editor are drawn by a Chromium of their own, started with the first one
and closed after three minutes without one: a page that loops or fails while it is being written
holds up no slide on air.

## What it needs

Chromium: the container image has it (`chromium-headless-shell`). Installed with `install.sh`,
install it yourself (`apt install chromium-headless-shell`, or `chromium`); DABforge finds it by
these names, or at `$DABFORGE_CHROMIUM`. Without it the built-in looks draw every slide and the log
says so once. The browser starts with the first slide of such a look, stays, and draws one slide
after the other; it takes some 100 to 250 MB of memory.
