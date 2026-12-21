<div align="center">

<img src="assets/readme/banner.webp" alt="MTC Calculator: artillery calculator for Multicrew Tank Combat" width="100%">

<p>
  <a href="https://mtc-calc.dev/"><img alt="Website: mtc-calc.dev" src="https://img.shields.io/badge/website-mtc--calc.dev-E4AE47?style=flat-square&labelColor=181E22"></a>
  <a href="https://github.com/Akureyri-i/mtc-calc/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Akureyri-i/mtc-calc?style=flat-square&label=release&color=E4AE47&labelColor=181E22"></a>
  <a href="https://github.com/Akureyri-i/mtc-calc/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Akureyri-i/mtc-calc/total?style=flat-square&color=E4AE47&labelColor=181E22"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-E4AE47?style=flat-square&labelColor=181E22">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-E4AE47?style=flat-square&labelColor=181E22"></a>
</p>

<b>English</b> · <a href="README.zh-CN.md">简体中文</a>

</div>

<br>

MTC Calculator is an artillery calculator for [Multicrew Tank Combat](https://www.roblox.com/games/95721658376580/Multicrew-Tank-Combat) that runs on top of the Roblox window. Place markers on the full map as usual: it calculates the elevation, azimuth and charge for each target and shows them next to the game's own readouts.

> [!NOTE]
> The calculator only reads what is shown on screen. It does not read the game's memory, inject anything into Roblox, or send any keyboard or mouse input to the game. Aiming, loading and firing are done by the player.

<p align="center">
  <img src="assets/readme/plan.webp" alt="Markers placed on the full map, each getting a firing solution in the plan panel" width="100%">
  <br>
  <sub>A replay of a real match: each marker placed on the full map adds its charge, flight time and arcs to the plan panel.</sub>
</p>

<table>
  <tr>
    <td width="50%" align="center"><img src="assets/readme/aim-off.webp" alt="The aim strip next to the game's readout, showing how far to raise and turn"></td>
    <td width="50%" align="center"><img src="assets/readme/aim-on.webp" alt="The aim strip on target, both dots green"></td>
  </tr>
  <tr>
    <td valign="top"><sub>In the gunner seat, the aim strip (left) sits next to the game's readout (right) and shows the target's angles and how far the gun still has to move.</sub></td>
    <td valign="top"><sub>Within the tolerance both dots turn green: ready to fire.</sub></td>
  </tr>
</table>

## Features

<table>
  <tr>
    <td width="40%" valign="top">
      <img src="assets/readme/plan-panel.webp" alt="The plan panel: loaded High charge blocked by a ridge at 186 m with 8× terrain lens, automatically recommending Low charge to clear it">
    </td>
    <td width="60%" valign="top">
      <h3>Plan panel</h3>
      <p>When the full map is open, the plan panel docks next to it and lists the distance, recommended charge and flight time of every marker and objective. Select a target to see its height difference, azimuth, marker precision, both arcs and a 1:1 terrain profile along the line of fire with an enlarged lens and map-specific scenery (trees, buildings, bunkers, hedges and water; toggle with <i>Profile scenery</i>).</p>
      <p>When the terrain or an unbreakable obstacle blocks the low arc, the panel switches to the high arc or another charge within the gun's elevation limits; destructible trees and fences are marked as MAY HIT, and time-fuze shells warn when the path exceeds the fuze limit. AUTO | MANUAL above the arcs switches the choice: click the other arc to keep it for that target, click AUTO to go back.</p>
      <br>
      <h3>Gunner panel and aim strip</h3>
      <img src="assets/readme/gunner-hud.webp" alt="Gunner panel and aim strip next to the game's angle readout">
      <p>In the gunner seat, the gunner panel and aim strip sit next to the game's elevation and azimuth readout and show the target's angles and how much is left to adjust.</p>
    </td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <img src="assets/readme/flight.webp" alt="Flight cards under the minimap: a pod's rockets down, another group in flight">
    </td>
    <td width="60%" valign="top">
      <h3>Flight cards</h3>
      <p>While the full map is closed, each shot gets a card under the minimap: on the left the arc over the terrain, with the shell flying along it and the seconds until it lands; on the right a view from above, north up, with the line of fire, the kill radius in red, the blast radius in amber and each shot's X.</p>
      <p>Shots from the same gun with the same shell and charge at one spot share a card, and every rocket of a pod is recorded; once they are down, the card says how many landed and how far from the predicted point. Choose the view's background in the settings under <i>Flight card view</i> (Terrain, Map or Off), or hide the panel with <i>Shell flight panel</i>.</p>
    </td>
  </tr>
  <tr>
    <td colspan="2">
      <h3>Status card and checklist</h3>
      <img src="assets/readme/status.webp" alt="The status card saying the game's text is not in English, and the checklist with each check" width="100%">
      <p>When the game's text is not in English, Roblox runs as administrator, the angles are not found at the gunner seat, the map data failed to download or the map is not recognised, a status card says why and what to do. Open the checklist from the card to see capture, game, seat and gun, map and firing at a glance.</p>
    </td>
  </tr>
  <tr>
    <td colspan="2">
      <h3>Loading hints</h3>
      <img src="assets/readme/loading.webp" alt="Green and red dots next to each charge in the loading menu" width="100%">
      <p>When the loading menu is open, each charge of each shell has a dot: green if it reaches the selected target, red if it does not. The panel also shows the recommended charge.</p>
    </td>
  </tr>
</table>

**Also**

- Recognises the current map and your gun position; open the full map once and it is set.
- Shows the predicted landing point on the map and detects where each shell actually lands; with rocket launchers it reads the count under the ammo slot and records each rocket.
- Cluster shells show the 90% and 50% bomblet footprints on the full map and in the flight card's view from above, and 90% AREA on the plan panel. The calculator automatically prefers an arc and charge where the bomblets disperse, or shows NO DISPERSE when none does. Their landing is the centre of all the bomblets' Xs.
- Markers A–K snap to the game's 5 m grid when zoomed in, right-click deletion and Clear all take effect immediately, and marker labels are read across display scales with an embedded font.
- The M270's shell and the charge changed with R are recognised; guns with a single shell type have it set as soon as the gun is recognised; VT and PF shells are told apart from the card and ammo bar icons.
- If the shell, charge or gun is recognised wrongly or not at all, click the SHELL or CHARGE row on the panel and choose it yourself. The choice stays with that ammo slot; choose Auto to go back to what is recognised.
- In a squad with several members placing markers, the top of the plan panel shows the number of markers per letter; click a letter to follow those markers, or click any member's marker on the full map to select it.
- Works on a private server's debug map: turn on *Private server debug map* in the settings.
- Adapts to the window size and Windows display scaling; tested from 100% to 225% (see the FAQ).
- English and Chinese interface, switched at the top right of the settings window; by default it follows the Windows display language.
- Comes with the ammunition data and updates it daily; map data (terrain, obstacles and map pictures) is downloaded in resumable blocks the first time each map is used.
- Resource use: about 0.15 to 0.3 of one CPU core and 100 to 200 MB of memory in the matches measured.

## Getting started

1. Download `MTC-Calculator.exe` (about 14 MB) from [Releases](https://github.com/Akureyri-i/mtc-calc/releases/latest) and put it anywhere; there is nothing to install.
2. Start Roblox, join [Multicrew Tank Combat](https://www.roblox.com/games/95721658376580/Multicrew-Tank-Combat), then run the program.
3. Take a gun's gunner seat, press M to open the full map once (to recognise the map and your position) and load a shell (to recognise the shell and charge). When the gunner panel and aim strip appear, the calculator is running.
4. Right-click on the full map to place a marker; its firing solution appears in the plan panel and the gunner panel.

The calculator has no window of its own. Its icon is in the notification area at the bottom right of the screen; right-click it to create a problem report, open the log folder or quit.

**Updating**: quit the old version from its notification area icon, then run the new one in its place. Your settings are kept.

**Requirements**: 64-bit Windows 10 version 1803 or later, or Windows 11, and the Roblox desktop app. On Windows 10 1803 and 1809 (such as LTSC 2019), and on computers where capturing the window directly fails, the calculator asks you to select the Roblox window in Windows' own capture picker each time Roblox opens. Earlier versions of Windows are not supported.

**Game settings**: please check:

- In the game's settings, GUNNER section: keep Align action bar at Center. The other GUNNER options (action bar colour, weapon selection layout, keeping the action bar expanded while loading, hiding the minimap when aiming) can be set as you like, but the action bar colour must not be white, grey or black.
- Turn off Roblox's automatic translation and keep the game in English.
- Do not use a font pack that replaces the game's fonts. Keep Text Size in Roblox's settings at the default or one step up; at two steps or more the game cuts its own text short and the calculator cannot read it.
- If Roblox runs as administrator, run the calculator as administrator too.

On first start the calculator asks whether to send anonymous statistics. Nothing is sent until you choose Send, and you can change it at any time in the DIAGNOSTICS section of the settings. When what is collected grows, players who chose Send are asked again.

## Privacy

The calculator runs on your PC, reads only the Roblox window, does not record what you type, and keeps its logs on your disk. With statistics on, it sends numeric records of shots and runs, without screenshots, player names or file paths. Problem reports are created on your PC and are only shared if you send them yourself. See [PRIVACY.md](PRIVACY.md) for details.

## FAQ

<details>
<summary><b>Is this a cheat?</b></summary>
<br>
The calculator does what a screen recorder does: it reads frames of the Roblox window and draws its own windows on top. It does not read, change or automate anything in Roblox, and every shot is aimed, loaded and fired by the player.
</details>

<details>
<summary><b>Which guns are supported?</b></summary>
<br>
Every weapon the game's data marks as artillery: self-propelled and towed guns, mortars and rocket launchers. Muzzle positions are calibrated with elevation and crew seat offset across the artillery roster (including M109, M109A6, 2S19, 2S33, 2S7, 2A64M, D-30, Centurion AVRE, M270, TOS-1A, Rocketetet and 60 mm mortar). The Sturmtiger's 380 mm rocket is marked as artillery in the data but has not been tested. Tank shells (such as the 125 mm gun's 3OF26) are not supported, as the game shows no elevation readout for them.
</details>

<details>
<summary><b>My screen is not 2560×1440. Does it work?</b></summary>
<br>
Usually. The calculator adapts to the window size and Windows display scaling. It was developed mainly at 2560×1440 and 150%, a full match was played at 1920×1080 and 100%, and 175%, 200% and 225% were tested on a 2560×1440 screen. Other screen sizes and scalings have not each been tested; if something is not recognised, please create a problem report as described below.
</details>

<details>
<summary><b>The shots miss. What should I check?</b></summary>
<br>

- Is the gun position current? After moving the vehicle, zoom in on the full map until your arrow is clearly visible, then click UPDATE GUN on the panel.
- Does the panel say MAY HIT? A shell can hit trees on the way; use a lower charge or the high arc.
- Were both dots of the aim strip green when you fired?

If shots still land far off after these checks, please create a problem report and, if you can, a screen recording of the landing.
</details>

<details>
<summary><b>How do I turn on the shell flight shown in the promotional video?</b></summary>
<br>
It shows on its own: after each shot, while the full map is closed, the flight panel under the minimap shows the shell flying along its path over the terrain and the seconds until it lands. It is turned on or off in the settings with *Shell flight panel*.
</details>

<details>
<summary><b>Windows says it protected my PC. Is it safe?</b></summary>
<br>
Windows shows this for programs that are not signed with a paid certificate, and this program is not signed. Click <i>More info</i>, then <i>Run anyway</i>. All source code is in this repository. Releases after 0.1.7 are built from it by GitHub Actions, which signs a record of each build that you can check, and you can build the program yourself (see below).
</details>

<details>
<summary><b>How do I report a problem?</b></summary>
<br>
Open the settings (the gear on the panel), click <i>Create report</i> in the Problem report row, and attach the selected zip file to an issue opened with the [problem report form](https://github.com/Akureyri-i/mtc-calc/issues/new?template=bug_report.yml). If the panel does not appear, right-click the calculator's icon in the notification area and choose <i>Create problem report</i>, or <i>Create problem report with screenshots</i> if the problem is something you can see. From the settings, tick <i>Screenshots</i> for the same. With screenshots the report includes the parts of the screen the calculator reads and pictures from recent moments it failed to recognise something; player names in the seat menu are blacked out.
</details>

## Known issues

- Shells fired while the gun is still turning can land more than 100 m from the predicted point.
- Destructible trees and fences are only marked as MAY HIT; flat shots can hit them if they have not been cleared in the match.
- On very flat high-charge cluster shots, a group of bomblets can still land outside the predicted 90% footprint.
- Target marks jitter a little while you drag the full map.
- On Zone 11 the zoomed full map is matched less reliably, and targets can flicker.
- Near the edge of a charge's range the recommended charge can switch back and forth.
- At 1920×1080 it uses about twice the CPU it does at 2560×1440 (around 0.3 of one core).
- Standing on your own empty vehicle's map icon after getting out, the gun position may not update.

Not supported yet: a manual mode without the map.

## Translations

The interface text is in language files under `crates/mtc-overlay/lang/` (`en.json` for English, `zh-CN.json` for Chinese). Pull requests adding a language or improving a translation are welcome; they are released in the next version and credited in the release notes. The game's own words (charges, shell and gun names, key letters) stay in English, as the game shows them.

## Building from source

You need Windows and a recent stable Rust (edition 2024).

```powershell
cargo build --release
cargo test --release
```

That build opens a console window for its output, which is useful while developing. The release program is built by `python -I tools/build/package.py`, with Rust 1.99.1 and the features `gui` (no console; the output goes only to the log file) and `bundle` (it carries the fonts in `assets/fonts` and the wiki's ammunition data, downloaded during the build).

Tests that need recorded gameplay skip themselves when the recordings are not on the machine.

### Checking a download

Releases after 0.1.7 are built by the [release workflow](.github/workflows/release.yml) on GitHub's machines from the tagged commit, and GitHub signs a build provenance attestation for the file. With the [GitHub CLI](https://cli.github.com/):

```powershell
gh attestation verify MTC-Calculator.exe -R Akureyri-i/mtc-calc
```

The output names the commit and the workflow the file was built from. The SHA-256 of the ammunition data the program carries is in the summary of that workflow run.

To check that the file was built from this source alone, build the tagged commit yourself with `python -I tools/build/package.py`. The script downloads the Windows SDK libraries the release is linked with (Microsoft's NuGet package, version and checksum fixed in the script). With Rust 1.99.1 and the C++ toolset the release is linked with, MSVC 14.44.35207 (Visual Studio 2022 17.14), the result is byte for byte the released file, as long as the wiki's ammunition data has not changed since: compare the SHA-256 of the data it carries with the one in the workflow summary. Another C++ toolset builds a program that works the same, with a different checksum.

## Credits

- [artillery-calculator](https://github.com/grand-hawk/artillery-calculator) by grand-hawk (MIT): the ballistics model and map configuration this project started from. Its map service provides the map pictures and height data.
- The [MTC wiki](https://multicrew.wiki) data service: weapon and ammunition data.
- [Montserrat](https://github.com/JulietaUla/Montserrat) (SIL Open Font License): the game's interface font, used to read the game's text and to draw the calculator's interface.
- [Titillium Web](https://github.com/accademia/Titillium) (SIL Open Font License): the game's map-marker font, used to read marker labels across display scales.

Multicrew Tank Combat and Roblox belong to their respective owners. This is a fan-made tool and is not affiliated with Roblox Corporation or the game's developers.

Released under the [MIT license](LICENSE). Parts are derived from other projects under their own licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
