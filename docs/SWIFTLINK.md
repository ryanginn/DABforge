# SwiftLink (MPBNL) and the DAB SLS Generator look

## Text and slides from SwiftLink

A station's SwiftLink makes its radio text (with DL Plus) and its slides for a multiplex. DABforge
takes them the way SwiftLink Mux does, without the files and without ODR-PadEnc in between: what
comes goes straight into the station's PAD.

1. The station makes a pairing code in its SwiftLink (Circuits & slides, **Multiplex links**),
   choosing which text and slideshow circuits the multiplex gets, and sends it to you.
2. In DABforge, at the station: **Radio text**, choose *SwiftLink (MPBNL)*, give the server
   (`https://streaming.mpbnl.nl` by default) and the code, **Pair**. The code works once, within the
   hour; it becomes a token in the config (`[station.dls.swiftlink]`). When the station gave a
   slideshow circuit too, the slides are paired at the same time (`[station.sls.swiftlink]`). Either
   can be switched on alone: **Slides**, *Slides from SwiftLink*.
3. Apply. DABforge keeps one request open to the server for each circuit; the server answers the
   moment something changes (within about a quarter of a second).

- **Text**: sent as it comes, its DL Plus tags, item toggle and running bit kept. It replaces the
  song line and the texts of the station; the break text while the station is silent still wins.
  When the station has no other source of song titles, the artist and title tagged in it are the
  song on air, so the slides drawn here (any look) follow SwiftLink's text.
- **Slides**: sent as they come (JPEG or PNG), with their category (`CategoryTitle`,
  `CategoryID/SlideID`) and click-through link. No slide drawn here goes out meanwhile.
- When the server does not answer, the last text and slide stay; the station's page says why. A
  station that removes the link stops it: DABforge says so and asks again every five minutes.
- The token is a credential: keep the config readable only by DABforge (install scripts do).

## The looks of SwiftLink and of the DAB SLS Generator

![The 28 looks, drawn by DABforge](screenshots/swiftlink-looks.png)

The 27 song designs of SwiftLink (`sl-default`, `sl-simple`, `sl-now-playing-bold`, `sl-art-centred`,
`sl-art-large-logo`, `sl-full-cover`, `sl-blur-cover`, `sl-split-light`, `sl-grey-bands`,
`sl-dark-stripe`, `sl-tall-capitals`, `sl-centred-dim`, `sl-tuning-dial`, `sl-poster`, `sl-record`,
`sl-instant-photo`, `sl-big-clock`, `sl-clean-white`, `sl-colour-wash`, `sl-up-next`,
`sl-lyric-card`, `sl-cassette`, `sl-centred-on-colour`, `sl-date-and-song`, `sl-cover-and-logo`,
`sl-navy-logo-beside`, `sl-modern`) and the slide of mrwish7's DAB SLS Generator (`sls-generator`)
are built-in looks: choose them in the gallery of a station's slides, or `style = "sl-poster"`.

- They are data (`crates/sls/layouts/layouts.json`), in SwiftLink's layout format, drawn by a port of
  its renderer (`crates/sls/src/layouts.rs`): text anchored and fitted the same way, groups of one
  size, `show_if`, `{Artist}` / `{TITLE}` / `{time}` / `{date}` / `{day}` / `{next_title}`.
- `station:logo` is the station's wide logo (else its square one), `station:square` its square logo.
- Colours: each design keeps its own unless the station sets its own colour (`accent`), or
  `colours = "logo"` / `"cover"` (the colour of the logo or of the cover), which then takes the place
  of the design's accent. For `sls-generator` that colour is the ground, as `backgroundColour` was.
- `sls-generator` without a song (a programme, ads) shows the logo large on that ground, as the
  generator's fallback slide does.
- SwiftLink's default faces (font1/font2, Proxima Nova) are commercial and not included: Montserrat
  stands in. A station's own fonts (`font_artist`, `font_song`) take the place of the artist and
  title fonts of any of these looks.
- The looks with a clock are drawn again every minute.

To see them all: `DABFORGE_LAYOUT_SHEET=sheet.png cargo test -p dabforge-sls layout_sheet -- --ignored`.
