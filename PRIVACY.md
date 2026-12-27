# Privacy

**English** · [简体中文](PRIVACY.zh-CN.md)

MTC Calculator runs on your PC and reads only the Roblox window. No information about you leaves
your PC unless you turn on statistics or send a problem report yourself.

## What it looks at

- **The Roblox window.** It reads the picture of the game window while it runs and draws its own
  windows on top. Frames are processed in memory and not saved. The exceptions are for a problem
  report with *Screenshots* ticked (see below): when it fails to read the angles, the view or a
  loading, it keeps the few small parts of the screen it had just read, in memory only, a few of
  each, for such a report.
- **Player names.** The seat menu shows the names of your crew. The calculator reads them to find
  which seat is yours. They stay in memory and are never written to disk or sent anywhere.
- **Keyboard and mouse.** Only while Roblox is the window in front, and only the keys it uses: M, X,
  F, the number keys 1 to 6, and the mouse buttons and wheel. It never sees what you type in chat,
  never blocks a key and never sends any input to the game. Its log notes when those keys were
  pressed.

## Logs

Every run writes a log to `%LOCALAPPDATA%\MTC Calculator\logs`: what it recognised, how long each
step took, some of your settings, the Windows version, and the graphics card's model and driver version.
While it waits for the game it also notes which programs have a window whose title begins with
"Roblox", without the rest of the title. Folders under your user profile are written as `%LOCALAPPDATA%`, `%USERPROFILE%` and
the like, and your Windows user name as `%USERNAME%`, so a log file can be shared as it is. The
newest 10 logs are kept, at most 50 MB and 30 days; older ones are deleted.
Open the folder from Settings, *Log files*, *Open folder*, or with *Open log folder* in the menu of
the calculator's icon in the notification area.

## Downloads

On first use, and later to check for updates, the calculator downloads:

- map data (terrain, buildings and trees on the map, map pictures) from `data.mtc-calc.dev`, run
  by this project, the first time each map is used (map pictures after start), and only for files
  not already on your computer;
- for maps not yet provided there, map pictures and heightmaps from `maps.artillery-calculator.com`,
  the map service of the original artillery calculator, and terrain layers from `data.mtc-calc.dev`;
- weapon and ammunition data from `data.multicrew.wiki`, the MTC wiki's data service.

When Windows is set to use a proxy (as the "system proxy" mode of many VPN clients does), the map
data is downloaded through it, and directly if it cannot be reached. These requests carry nothing
about you or your games. Like any website, the services see your IP address.

## Statistics (optional)

Statistics are used to improve the ballistics and recognition for guns, maps and PCs the
developers have not tested.

- **Off until you agree.** At start the calculator asks whether to send them, until you choose
  *Send* or tick *Don't ask again*. Change it at any time in Settings, *DIAGNOSTICS*,
  *Share statistics*.
- **What is sent**, every 10 minutes and when you quit, to `stats.mtc-calc.dev`:
  - one record per shot: the map, weapon, shell and charge, the ammo slot (1-based) and how many
    same-trajectory shell types remained undecided, the angles you fired at, when you
    fired (seconds since the calculator started), the gun barrel's health ring reading (0 to 1, when
    shown), the seat you sat in when the gun's position was read, the mean game frame interval (ms)
    during the shot's flight, the gun's
    and the impact's positions on the map, the predicted and the actual landing and how
    late the shell landed (s), where the calculator took the muzzle to be (measured for the weapon,
    from the vehicle's shape, or as for another weapon), the trajectory arc length (m), which map
    view the gun and the landing were read on and how large a metre was there, and how sure the
    calculator was of each reading; how much the angle readout moved in the 2 seconds before the
    shot; since the previous shot, how many times you changed seat or sat in the driver's seat,
    how many times you pressed UPDATE GUN and how far the gun moved; how far the gun position the
    firing solution used was from where the gun was, and how many shots ago it was set; the
    selected target's position and the angles the solution gave for it; where the shell was
    recognised from (the loading card, the ammo bar's icon, the data, or your pick) and whether you
    picked the charge; whether the shot flew the low or the high arc, the map data version and what
    kind of surface or obstacle the predicted landing stopped on (ground, water or an obstacle
    kind), and whether, what kind and how far out and from the line of fire trees, fences or other
    obstacles stood in its path; for cluster shells, the predicted 90% footprint's length, width
    and centre offset, where on the map their
    bomblets' landing marks showed around the predicted landing, as distances along and across the
    line of fire (their centre and spread to 0.1 m, and how much showed in each square of 20 m or
    more) and when each part first showed, and which map views the calculator read them on. With rocket launchers,
    automatic grenade launchers and other weapons that fire several rounds per loading, a press of
    the fire key that no landing was seen for is recorded too (the same, with no landing);
  - one record per run: the calculator's version and build, how many minutes it ran, in all and at
    each window size, the Windows version, the graphics card's maker and whether it
    is dedicated or integrated, the number of CPU threads, the window size, display scaling and
    display refresh rate (Hz), how well it found things on screen (how far from where expected, how often each part (the angles, the weapon name, the ammo cards, the count under the ammo slots, the map's objective letters and markers, your arrow) was found and read and how the map was recognised, how often something was not found for a while, how often each problem the calculator tells you about (the game's text not English, the angles not found at the gunner seat, the map data failing to download, the map not recognised, Roblox running as administrator) came up and went away), the text sizes it settled on for the angle readout and the ammo cards, its CPU
    and memory use (and, at its peak, how much was its own, the graphics driver's, the heightmaps'
    and video memory), the game's typical frame interval and the calculator's own delay (ms), how often it could read the angles (in all and on each map) and how often a read was saved because they had not changed, the weapons and maps it recognised, weapon
    names it could not match (the game's text), the shells, charges and guns you picked by hand,
    what it had read for them, your seat then and what its reading was based on, counts of loads, shots and seat menu reads, how the map data downloads
    went (how many files were missing, arrived or failed, how fast, how often and how long a connection stalled,
    how much of a file failing part way was lost, how many chunked-download blocks arrived, were
    retried or were reused from an earlier run, whether a proxy was used), how it captures the Roblox window (directly, or
    picked in Windows' capture picker, with the error code when capturing it directly failed), your settings, and how many times it crashed.
- **When the Roblox window cannot be captured at all**, the message saying so asks whether to send this to the developers
  (when statistics are already shared it is sent without asking). Only if you choose to send it, one record goes: besides
  the calculator's version, the day and a random id, it holds only the Windows version, the graphics card's maker and
  kind, and the errors (Windows' error code and message, or a fixed phrase such as "closed without a pick"). It does not
  turn statistics sharing on.
- **What is never sent:** screenshots, any player's name, chat, key presses, file paths, your
  computer's or your account's name, or the time of day.
- **Records cannot be traced to you.** Each kind of record carries its own random number made at
  start, so shots cannot be matched to runs, runs cannot be matched to each other, and nothing
  connects them to you. The only times in them are the day, how many minutes a
  run lasted, and when each shot was fired in seconds since the calculator started, not the time of
  day.
- **On the server** (a Cloudflare Worker with a database, run by this project) each record is kept
  with its day only. Your IP address is used briefly to limit how often requests are accepted and is
  not stored, nor is the time a record arrived. Records older than 12 months are deleted
  automatically.
- **Released builds only.** With each upload the calculator names the SHA-256 checksum of its own
  program file, and the server takes the records only when it is a released build's. The checksum is
  the same for everyone with the same version, says nothing about you or your PC, is in none of the
  records and is not kept. Records of a program that was changed are refused; one built from a
  version's source unchanged is the released file and is taken.
- **See it yourself.** Settings, *DIAGNOSTICS*, *View data* opens exactly what is waiting to be
  sent.
- Because the records carry no identity, we cannot find or delete one person's records. Turning
  sharing off stops new ones. If what is collected ever grows, the calculator asks you again.

## Problem reports

Settings, *Problem report*, *Create report* (or *Create problem report* in the menu of the
notification area icon, when the panel doesn't show) makes a folder on your PC, and the same files
as one zip beside it, with:

- `report.txt`: the calculator's version, the window size and scaling, the weapon, your settings,
  the problems the calculator detected, and room for you to describe the problem;
- `records.jsonl`: this run's statistics records, whether or not sharing is on (left out when no
  game window was being read);
- `log.txt`: the last 10 minutes of the log, with folder paths replaced by placeholders;
- `places.json` (when the game window is being read): where in the captured picture each of the
  screenshots below was taken, the picture's size, the window's client area in it and the display
  scaling, and where the calculator had found the angle readout, the loading area and the hint row
  on screen and at what text size, which map view showed, and the game's action bar colour and
  weapon layout; no picture content;
- only if *Screenshots* is ticked, or the report is made with *Create problem report with
  screenshots* from the notification area icon, and the game window is being read: pictures of the
  parts of the screen the calculator reads (the angle readout, the loading area, the map view it
  recognised, the hint row under the full map, the minimap's M key, the two one-pixel lines that tell
  the sight view, the seat menu), with the names
  in the seat menu blacked out, and the pictures it
  kept of recent moments it failed to read the angle readout, the map view or a loading (only those
  parts: the angle readout, the hint row under the map and the minimap's M key, the loading area),
  and of recent shots whose landing was not found or was far from the prediction (the angle readout
  as the shot was fired, the map view as it was due to land).
  Each is named with the second of the log it was taken at.

Nothing is sent. You decide whether and where to share the zip or the folder, for example in a
GitHub issue.

## Questions

Open an issue on [GitHub](https://github.com/Akureyri-i/mtc-calc/issues).
