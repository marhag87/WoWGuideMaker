# WoWGuideMaker Dump

A small addon that records data only the game client knows, for `wgm import`:

- where every map sits in the world, to convert zone percentages to world yards;
- flight master node positions;
- which flight nodes connect directly. This is recorded each time you open a flight map at a
  flight master.

## Install

Copy or link this folder into the game's addon folder, for example:

```powershell
# From the repo root:
New-Item -ItemType Junction -Path "D:\Games\World of Warcraft\_forever_\Interface\AddOns\WoWGuideMakerDump" -Target "$PWD\addon\WoWGuideMakerDump"
```

## Use

1. Log in with any character and type `/wgmdump`. It prints how many maps and flight nodes it
   recorded.
2. Type `/reload`, or log out, so the game writes the SavedVariables file.
3. Optional: open the flight map at flight masters you visit. Each visit adds the direct
   routes from that node. `/reload` again afterwards.
4. Run the import with the SavedVariables file:

   ```powershell
   cargo run --release -p cli -- import --questie "D:\Games\World of Warcraft\_forever_\Interface\AddOns\QuestieDB" --dump "D:\Games\World of Warcraft\_forever_\WTF\Account\<ACCOUNT>\SavedVariables\WoWGuideMakerDump.lua" --out out\dataset.ron
   ```

   With the OpenMap addon installed, add `--openmap` (its addon folder) and `--openmap-saved`
   (its SavedVariables file) for the complete flight network, transports and measured flight
   times. The dump's recorded routes then serve as a cross-check.

The addon only reads game data and prints a line in chat. It does nothing in combat and has no
UI.
