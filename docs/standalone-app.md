# Standalone app

The hosted web app is the main product. A downloadable app is still planned (see
[architecture.md](architecture.md#products)); how it is packaged isn't decided. This doc keeps
what has been tried, so the decision starts from it.

## What it would be for

- **Faster planning:** native code instead of WebAssembly, and a few threads instead of one,
  each trying candidate steps; results combined in a fixed order, so the guide stays the same.
- **Playing alongside the game:** the player levels on the machine that plans. Planning threads
  run at below-normal priority with a thread cap, as the CLI's heavy jobs do, so the game comes
  first.
- **Reading SavedVariables directly** instead of pasting character strings
  ([replanning.md](replanning.md)).

How heavy planning is decides how much this matters. A data point: the Night Elf Hunter 1-60
(`plans/long/nightelf-hunter-1-60.ron`) over the navigation graphs took 14 minutes natively, at
below-normal priority (about 3 minutes without the graphs), on 2026-11-30; since the planning-time
pass of 2026-12-01, about 4 to 6 minutes (six plans at once). Where that time goes:
[architecture.md](architecture.md#where-planning-time-goes-profiled-2026-11-30).

## Planning on the GPU: no

Looked at 2026-11-30 and ruled out:

- **The work doesn't fit.** A GPU is fast at the same small calculation on thousands of
  independent values. The planner is long chains of branchy, dependent work: try a candidate
  step, simulate it, search the way between two NPCs, each depending on the last.
- **Determinism.** Floating-point results differ between GPU vendors and drivers, so two
  machines could give different guides.
- **The game.** GPU work shares the card with the game's rendering, and there is no
  "below normal" for it: long GPU jobs would make the game stutter.

The one data-parallel part, building the navigation graphs from the terrain, is an offline
step that already runs on several threads (and has the same determinism problem on a GPU).

## The gpui trial (2026-11-30)

[gpui](https://github.com/zed-industries/zed/tree/main/crates/gpui) is Zed's GPU-rendered Rust UI framework: flexbox layout and
Tailwind-like styling, so it feels close to the web. [gpui-kit](https://gpui-kit.com)
(Longbridge, Apache-2.0) adds 60+ components (inputs, selects, tables with virtual rows) and pins
a matching gpui release (`gpui-pre`). A throwaway app was built with gpui-kit 0.11: a plan
picker, the step list (`uniform_list`), and the map (a `canvas`: the zone art with
`paint_image`, routes with `PathBuilder`, zoom, pan and following the list), on the same core
crates, planning on a below-normal thread. It was never part of the repository.

### Native

| | |
|---|---|
| First release build | 6 min 50 s (3 jobs, below-normal priority) |
| Rebuild after an edit | 18 s |
| Executable | 27 MB |
| Memory | About 420 MB, mostly the dataset with its navigation graphs |
| Idle | Under 1% of one core: it only redraws when something changes |
| Code | About 1,330 lines for the list, the map and planning |

How it was to write:

- The components (select, buttons with a loading state, light and dark themes) worked
  straight away.
- The map was the real work: drawing, clipping, zoom, pan and clicking on markers by hand,
  colours and dash patterns in code rather than CSS. The web app's SVG map is about as much.
- The API moves: two event names had been renamed even within the pinned release.
- `uniform_list` needs rows of one height; rows that grow with their text need gpui's `list`.
- No text selection or copying in the step list, and no find in page, unless built.

### In the browser

gpui has a browser backend (`gpui_web`: WebGPU, falling back to WebGL2, drawing the page into
one canvas), and the same code built for it:

- **Nightly Rust.** gpui-kit turns on the backend's default `multithreaded` feature, whose
  `wasm_thread` uses a nightly-only language feature even when no thread is started. It can't
  be turned off without patching gpui.
- **Fonts embedded.** A browser gives gpui no system fonts: without one bundled it panics on
  the first text.
- **Size:** 19.2 MB of WebAssembly (6.6 MB gzipped), against the Yew page's 1.5 MB plus the
  1.7 MB planning worker. (The trial embedded two planned guides, 2.6 MB of that.)
- **Smooth:** stepping through a 2,492-step guide, with the map gliding each step, frames took
  4.2 ms at the median and 16.5 ms at most; it only redraws when something changes. Clicks,
  keys, the wheel, the plan picker and resizing all worked.
- **A canvas, not a page:** no text selection, find in page or screen readers.

So one gpui UI could serve both the app and the hosted page, at the price of a much heavier,
nightly-built page.

### Decision

Set aside. Needing nightly Rust is a big turnoff (the player, 2026-11-30). The web app stays
in Yew, and was redesigned there (2026-11-30).

Worth looking at again if gpui's browser backend builds on stable Rust, or if the app should be
native only, with its own UI next to the Yew page (two UIs to keep in step).

## Options left

- **The web app in a native webview** (Tauri or wry): one UI; planning moves to native
  threads. A bigger dependency, and the UI stays HTML.
- **A native binary serving the Yew UI locally**, planning on native threads.
- **The CLI only**, if the web app is fast enough.
