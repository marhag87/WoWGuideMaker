# WoWGuideMaker web app

A lightweight Yew app, built with Trunk: pick a character and settings, plan a guide in the
browser, read it, and download it as Markdown or as a RestedXP guide addon (a zip that unpacks
into `Interface/AddOns/WoWGuideMaker_Guide`).

Everything runs client-side. The page fetches the dataset as a static file and plans in the
browser, so it can be hosted anywhere static (GitHub Pages, Cloudflare Pages).

## Build and run

The dataset is derived from QuestieDB, so it isn't committed. Make it from an imported dataset
(see the main README), then serve the app from this folder:

```powershell
cargo run --release -p cli -- web-data --dataset out\dataset.ron
```

```powershell
cd crates\web; trunk serve --release --port 8080
```

`trunk build --release` writes the static site to `crates/web/dist`.

## Testing

`crates/e2e` tests the built site in headless Chrome, driven over the DevTools protocol (like
Selenium, without a driver to install). It serves `dist` itself:

```powershell
cd crates\web; trunk build --release; cd ..\..
```

```powershell
$env:WGM_E2E = "1"; cargo test -p e2e
```

One scenario covers loading the data, planning, the profession and camping checkboxes, both
downloads (caught in the page and checked), the guide string, a pasted character string (a bad
one and a good one, re-planned from), a second race, and skipping a quest (re-planned without
it, kept across a reload, then unskipped). It takes about 30 seconds.

## What it does

- **Settings:** race (with its starting area), class, group size, target level, highest quest
  level (your level by default; higher only when nothing else is left), how strongly to prefer
  quests at your level, professions, Camping 101 recipes, and whether to run the improvement
  pass.
- **Planning:** on the page's main thread for now. Tauren Hunter 1–10 takes about 14 s with
  the improvement pass and 5 s without; the page shows "Planning…" meanwhile.
- **Route view:** every step with what to do, where, the predicted time, and mobs to kill on
  the way, grouped by predicted level.
- **Your character:** paste the string from the addon (`/wgm`, Copy my character); the page
  re-plans from where you are, with race, class and progress from it.
- **Skipping quests:** each quest step has a Skip button: the quest is never planned (and
  abandoned if it's in your log) and the page re-plans. Skipped quests are listed with the
  settings, each with Unskip, and kept in the browser's local storage (`wgm.skip`).
- **Version:** the page shows the commit it was built from (`build.rs` sets `WGM_BUILD`; a
  `+` means uncommitted changes), and stamps it into the guide strings it makes, as
  `-- WoWGuideMaker web app <commit>` after `#version`. Guides from the page are named with
  it instead of `v1`: "Tauren Hunter 1-16 (from level 11) b9d50ff".
- **Copy guide for the game:** the guide as a string for the addon's Import guide box, which
  hands it to RestedXP. No files.
- **Downloads:** Markdown, and the RestedXP addon as a stored (uncompressed) zip written by
  `src/zip.rs`.

## Sizes

- `dataset.cbor`: 7.4 MB, 1.6 MB gzipped (static hosts compress it).
- The app: about 1.1 MB of WebAssembly.

## Not yet

- A Web Worker for planning, so the page stays responsive.
- Shareable settings URLs, and the other settings kept in local storage.
- Starting areas other than Northshire and Camp Narache are Classic's **(verify)**; Forever's
  Skyborne races aren't offered yet.
