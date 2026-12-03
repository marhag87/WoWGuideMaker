# Distribution

How the web app reaches testers: friends who aren't developers, on a group call with the
player, who open a link. The source is public at
<https://github.com/marhag87/WoWGuideMaker> (GPL-3.0); the site is built on the player's own
computer and uploaded. The player: "If we're uploading stuff anyway, lets just keep all
building on my local computer. It'll have a better cache anyway": the navigation graphs, the
dump and the zone art need the game client, so they could never be built elsewhere.

## Hosting

Cloudflare R2. R2 has no per-file size limit that matters here (the worker's dataset is
82 MB), costs nothing for downloads, and serves each file with the `Cache-Control` it was
uploaded with, which is what the caching below relies on.

For now the bucket's public `r2.dev` address is the site, with testers opening
`…/index.html` (r2.dev has no rewrite rules, and serves nothing at `/`). Cloudflare rate-limits
r2.dev and means it for development; a handful of testers is fine. A custom domain later
(about $11 a year) lifts the limit, adds Cloudflare's cache, and takes a rewrite rule from `/`
to `/index.html` **(verify)**. Every file sits at the bucket's root, as the page asks for them
(`/web-<hash>.js`), so the same release works on either.

## A release

`wgm release` (run from the repo root, after `wgm web-data`) makes `out/release/<id>/`:

| File | Name | Cache |
|---|---|---|
| The page | `index.html` | checked every time |
| Which release is current | `release.txt` | checked every time |
| OpenMap's licence | `OpenMap-MIT.txt` | checked every time |
| The page's code and style | `web-<hash>.js`, `web-<hash>_bg.wasm`, `style-<hash>.css` (Trunk's names) | kept |
| The planning worker | `worker-<release>.js`, `worker-<release>_bg.wasm` | kept |
| The worker's dataset | `dataset-<hash>.cbor` | kept |
| The page's dataset | `page-<hash>.cbor` | kept |
| Map art: the zones, the continents and their lists | `maps-<hash>/` | kept |
| The page's icon | `favicon-<hash>.png` (Trunk's name) | kept |
| The addon | `WoWGuideMaker-v<version>-<hash>.zip` | kept |

- `<hash>` is a hash of the file's content (FNV-1a), so a file that didn't change keeps its
  name, and browsers keep their copy, from one release to the next.
- The release id (12 hex digits) is a hash of the commit, any uncommitted changes
  (`--allow-dirty`; refused otherwise) and the hashes of the two datasets, the map art and the
  addon (the code follows from the commit).
- The page is built knowing these names: `wgm release` runs `trunk build --release` with
  `WGM_RELEASE_ID`, `WGM_DATASET_FILE`, `WGM_PAGE_FILE`, `WGM_MAPS_DIR`, `WGM_ADDON_FILE` and
  `WGM_ADDON_VERSION` set (`crates/web/build.rs`), then renames the files Trunk copied.
- The addon's `.toc` in the zip has its version stamped with its content, `1+dd3f8d07`, so a
  character string says exactly which addon made it.

## Caching

The player: "I don't want any issues because they're using old files." A static host serves
whatever file is there now and ignores `?v=`, so the page's usual way of asking past the
cache (`dataset.cbor?v=<hash>`, still used under `trunk serve`) isn't enough on its own:

- **An old page and new files.** A tab left open across a release, or a page the browser kept,
  would fetch the new worker or dataset under the old name, and pair old code with new data.
  In a release every file the page fetches has its own name, and the upload keeps the
  previous release's files, so an old page keeps working on its own files.
- **Knowing a release is out.** The page fetches `release.txt` past every cache when it opens,
  when its tab comes back to the front and before each plan. When it names another release,
  the header offers "New version: reload". The characters, settings and guide are kept in
  the browser across it; the guide, planned with the older version, is marked so, with Plan
  again (crates/web/README.md, "Kept in the browser").
- **The page itself** is the one name that stays, so it is uploaded to be checked every time;
  everything else can be kept for a year.

## The addon

A release ships the player's addon (`addon/WoWGuideMaker`, its `.toc` and Lua) as a zip that
unpacks to its folder in `Interface/AddOns`, with its version stamped with its content
(`## Version: 1+dd3f8d07`). The Characters panel links it ("Get the addon"). The addon puts
its version in every character string, so a card pasted from another release's addon, or from
one too old to say, warns "Copied with an older addon: get the new one". An addon run from a
copy of the repository says `1`, without `+`, and never warns: it's the developer's.

## Reports from testers

The player: "We're in a group call all the time, but we should make sure they can give me the
relevant data when there is a problem."

- **From the game:** the addon's character string is the report from the game. It holds the
  snapshot, the last 500 logged events (accepts, turn-ins, level-ups, each with its `/played`),
  the addon's version, and the guide and step RestedXP has the character on (its own saved
  `RXPCData`).
- **From the page:** "Copy report" in the header copies one string, `WGM1R:` + base64 of
  Deflate-compressed CBOR (`exchange::report`), holding:
  - the page's commit and release, the time and the browser;
  - the settings;
  - every character string as pasted (one that didn't read too);
  - the last plan's summary;
  - any error (the data not loading, the planner failing, a character that didn't read).
- **Reading one:** paste it into a file and run `wgm report <file>`. It prints all of that,
  the settings as JSON, and writes each character string to `out/report/character-1.txt` and
  on, for `wgm replan --snapshot`.

## Uploading

`wgm upload out/release/<id>` puts a release in the R2 bucket, over its S3 API (`rusty-s3`
signs, `ureq` sends). It reads the bucket and its key from the environment, set once by the
player and never written anywhere else:

| Variable | Value |
|---|---|
| `WGM_R2_ENDPOINT` | `https://<account id>.r2.cloudflarestorage.com` |
| `WGM_R2_BUCKET` | the bucket's name |
| `WGM_R2_ACCESS_KEY_ID`, `WGM_R2_SECRET_ACCESS_KEY` | an R2 API token with Object Read & Write on that bucket only |

- **Order:** the release's content-named files not in the bucket yet (a name is its content,
  so one that's there is the same file), then `OpenMap-MIT.txt` and `index.html`, then
  `release.txt`. A page never points at a file that isn't up, and open pages learn of the
  release once it all is.
- **Headers:** content-named files `Cache-Control: public, max-age=31536000, immutable`, the
  three entry files `no-cache`; each its `Content-Type` (`application/wasm` for the wasm, so
  browsers compile it as it streams in). Datasets, code, style and the map lists go up gzipped with
  `Content-Encoding: gzip`, which browsers undo by themselves. On r2.dev (first release,
  2026-12-01) the worker's dataset comes down as 39.6 MB instead of 82.2, the page's wasm as
  0.55 MB instead of 1.6, and the page plans from them.
- **Old releases:** `releases.ron` in the bucket lists each release's files, newest first. The
  release before stays whole, so a tab left open on it keeps working; files only older
  releases had are deleted.

`--to <folder>` uploads to a folder instead, the same way but without headers or gzip:
`out/release/site/` stands for the bucket, served by the `release-site` preview
(`.claude/launch.json`, port 8083). Writing another id into its `release.txt` shows the reload
offer.
