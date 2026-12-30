# PoE Pad Price Check

A small helper for **Path of Exile 1** when you play with a **controller** (Steam Controller through Steam Input).

In controller mode the game ignores the keyboard, so the normal "Ctrl+C on an item" price tools do not work.
This app instead **reads the item box from the screen**: you look at an item, **hold B for half a second**, and a
small box with the price shows up next to the item for a few seconds. No Steam settings to change.

- Uniques, currency, gems, divination cards, fragments, scarabs, essences, maps, oils and so on: price from **poe.ninja**.
- Rare items: a search on the **official trade site** with the item's main stats.
- It never changes game files, never reads game memory and never sends keys or clicks to the game.
  It reads your controller buttons and takes a picture of the screen when you hold the button.
  While Path of Exile runs, it keeps the controller's own mouse mode off, the same as Steam does
  (you won't notice a change while Steam runs). It sends nothing else to the controller.
  When the game closes, the app lets go of the controller completely.
- The price box never takes focus and clicks go through it, so it does not get in the way of the game.

## Install

1. Build the app (see **Build** below) and put `poe-pad-pricecheck.exe` in a folder of its own.
   Put `SDL3.dll` (64-bit, from the [SDL 3 releases](https://github.com/libsdl-org/SDL/releases)) next to it.
   It lets the app see your controller buttons. Without it only the keyboard key works (the log then says "pad: not available").
2. For the timeless jewel finder, copy the folder `data\timeless` to the same place, so it is `data\timeless` next to the exe.
   Its `pob` subfolder is only for building the data and is not needed:
   `robocopy data\timeless <app folder>\data\timeless /E /XD pob`
   Without that folder the jewel finder shows "timeless data missing"; the price check works as before.
3. Double-click `poe-pad-pricecheck.exe`. Nothing opens; a small icon appears in the tray (bottom right, near the clock;
   it may be hidden under the `^` arrow).
4. Optional: to start it with Windows, press `Win+R`, type `shell:startup`, press Enter, and put a shortcut to the
   exe in that folder.

Its settings file, log and debug pictures live in `%LOCALAPPDATA%\PoePadPriceCheck`.
The tray menu has **Open log** and **Open config** so you don't need to look for them.

## Build

You need Windows and [Rust](https://rustup.rs) (the MSVC toolchain).

1. The font is free to use but may not be passed on, so it is not in this repository. Download "PC (TTF)" from
   <https://www.exljbris.com/fontin.html> and put `Fontin-SmallCaps.ttf`, `Fontin-Regular.ttf` and `Fontin-Bold.ttf`
   in `assets\fonts`. Without them the build stops.
2. `cargo build --release`. The exe is `target\release\poe-pad-pricecheck.exe`.
3. `cargo test` runs the tests. Tests that need private screenshots skip themselves.

## The controller button

Nothing to set up: **hold B for half a second** while an item box is open. In the inventory and stash B does
nothing in the game, so the item box stays open.

- A short tap of B does nothing in this app, so you can still use B in the game as normal.
- Holding B longer only checks the price once. Let go and hold again for a new check.
- If you hold B in a fight and there is no item box, the app shows nothing at all (it only writes it in the
  log), and it ignores B holds for the next 3 seconds so fights are not slowed down.
- Only the new (2nd gen) Steam Controller is used. Every other controller, the original Steam Controller too,
  is ignored.
- After the controller reconnects or the game restarts, a B that is still held does nothing: let go and hold again.
- It only works while Path of Exile 1 is the active window.
- You can pick another button or a longer/shorter hold in the config (`pad_button`, `pad_hold_ms`, see Settings).

## Optional: a back grip as a keyboard key (Steam)

You don't need this. It is a second way, for example if you'd rather use a back grip button than B.
The app also listens for one keyboard key, and Steam Input can turn a back grip button into that key.
The default key is **F13** (a key no keyboard has, so it never clashes with anything).

1. In the Steam Library, right-click **Path of Exile** -> **Properties** -> **Controller**. Make sure Steam Input is
   on (Enabled / default). Or start the game, press the Steam button, and open **Controller settings**.
2. Click **Edit Layout**.
3. Open the **Back Grip Buttons** section (sometimes called "Grips" or "Back buttons") and click the grip you want,
   for example **R4**.
4. In the picker choose the **Keyboard** tab. F13 is not in Steam's list, so:
   - **Try this first:** keep the key picker open, then right-click the app's tray icon and pick
     **Send F13 in 5 s**. You have 5 seconds to get back to the Steam picker. If the grip now shows F13, you are done.
   - **If that does not work:** pick a key the game and Steam don't use, for example **Numpad /** or **Insert**.
     Then open the app's config (tray icon -> **Open config**) and change the `hotkey` line to the same key,
     for example `"hotkey": "Numpad /"`. Save, then quit the app (tray -> Quit) and start it again.
     Don't use F12 (Steam uses it for screenshots).
5. Close the layout editor. Steam saves it for this game.

## How to use

1. Start the app, then Path of Exile 1 (the order does not matter).
2. In the game, move to an item so its info box is open (inventory, stash, or on the ground).
3. Hold **B** for half a second (or press your grip key if you set one up).
4. A small box shows **working...**, then the price (after a second or two; a rare item can take a bit longer).
   It disappears by itself after 6 seconds.

### Rare items: the search window

For a **rare** item a bigger window opens on top of the game. The game stays the active window, so your
controller keeps working as normal; the window only listens to three buttons that do nothing in the inventory:

| Button | Tap | Hold |
| --- | --- | --- |
| <img src="docs/buttons/r2.svg" height="24" alt="R2"> | Move the highlight down | Raise the lowest value of the stat (keeps going while you hold) |
| <img src="docs/buttons/l2.svg" height="24" alt="L2"> | Move the highlight up | Lower the lowest value of the stat (keeps going while you hold) |
| <img src="docs/buttons/b.svg" height="24" alt="B"> | Turn a stat on or off, or press the highlighted button | Close the window (about 0.6 seconds) |

Let go of the B you held to open the window first.

- Every stat of the item is listed with a checkbox. All are **on** at first, with the lowest value the search looks for.
- **Search again** searches with your changes. **Sort** switches between cheapest first and newest first
  (the app remembers it).
- **League**: each B tap picks the next league (Covens, Hardcore Covens, Standard...) and searches again. The app
  remembers it and uses it for every price. The league name is always shown small in the window title.
- Below that: up to 20 listings with the currency icon, the price, and how long ago it was listed.
- **In-game steps**: a B tap swaps the listings for the steps to find the same item in the game's own **Trade
  Market** (you type them yourself, the app never presses anything in the game): the item class or base if the
  search uses one, then each stat that is on, as `Stat: <text> (<kind>), min N`. The kind is the filter type the
  market shows, for example explicit, implicit, crafted, enchant, fractured or pseudo. Tap B on it again to get
  the listings back.
- The two bottom lines of the window show these buttons as pictures, so you do not have to remember them.
- The window also closes when you switch away from the game (alt-tab) or the game closes.
- The window also closes by itself when the item box is gone from the screen (for example when you close the
  inventory). The app looks for the item box about once a second; it closes after 2 checks in a row without it.
- While the window is open, holding B does not start a new price check.

**Heist contracts** (and blueprints) get the small price box, not this window. It searches the same contract type
and job (and a similar area level); flavour lines never count as stats. Above the listings a line shows the heist
target and its poe.ninja price, for example `Target: Mirror of Teklatipitzi ~...`.

If you would rather get the small popup for rares too, set `"interactive_window": false` in the config.

### Other items

Uniques, currency, gems, cards, maps: a small popup with the poe.ninja price (with the currency icon) and the
cheapest trade listings. Cheap currency shows as "68 per" (68 for one chaos). It closes by itself.

The title in the box has the item's colour (unique = orange, rare = yellow, magic = blue, gem = teal...).
"low confidence" means very few items are listed, so the price may be off.

Short messages you may see. **With B:** nothing is shown unless an item box is found (that also goes for
"Screen capture not available" and the other errors). If holding B never shows anything, try the keyboard/grip
key, or check the log (tray -> **Open log**).

| Message | What it means |
|---|---|
| No item box found | No item info box was on screen when you pressed the keyboard/grip key. Open the item box first. (With B the app shows nothing in this case.) |
| Could not read item | The box was found but the text could not be read. |
| No poe.ninja price for this item | poe.ninja does not list it (or it is too cheap to list). |
| no matches | The trade site found nobody selling a similar rare. |
| trade busy, try again in N s | The trade site asks us to slow down. Wait that many seconds. |
| price lookup slow, try again | The price sites took too long (slow internet). Press again; the second try is usually quick. |
| still busy with the slow lookup | The slow lookup is still running. Wait a few seconds, then press again. |
| Screen capture not available | Taking the screen picture failed (see the log). It is tried again on every press. |

## Timeless jewel finder

Finds the timeless jewel (and the seed) that gives you what you want, and tells you what a jewel you hold does.

**How to open it**

- **Controller:** open the **Inventory** tab, then **hold R2 or L2 for about 1 second**. A menu shows over the
  game; pick **Timeless jewel finder**. It only opens from the Inventory tab (the app looks for the inventory grid
  next to a lit tab in the game's top menu bar). It does not open with the stash open (there L2/R2 flip the
  stash tabs), on the Passives tab, or in a fight. After a hold that finds no Inventory tab, R2/L2 holds are ignored
  for 3 seconds.
- **Explain a jewel:** hover a timeless jewel in the inventory or the stash and **hold B** (the normal price check).
  This works in both; only the R2/L2 menu needs the Inventory tab. The window says in plain words what the jewel's name (the keystone) and its seed number do, with a button to price
  exactly this jewel on trade. Without a controller (the keyboard key) the same window opens for the mouse while
  the game is in front. With `interactive_window` set to `false` you get the small price popup instead (the
  poe.ninja price plus one line with the keystone).
- **Mouse and keyboard:** tray icon -> **Jewel finder**. This opens the same window without looking for the
  inventory, also when the game is not running. It is for the mouse only: the controller stays with the game, and
  the price check and the R2/L2 menu keep working while it is open (the R2/L2 menu or a jewel price check replaces
  it, a rare window closes it). It stays open until you close it (right click on the first screen). Picking
  **Jewel finder** in the tray while the controller window is open turns that window into this mouse-only one.

Like the rare window, the game stays the active window, so the controller keeps working in the game too. Let go of
the button you held to open it first.

| Button | Tap | Hold |
| --- | --- | --- |
| <img src="docs/buttons/r2.svg" height="24" alt="R2"> | Move the highlight down (on the tree picture: next jewel socket) | Jump 10 rows down |
| <img src="docs/buttons/l2.svg" height="24" alt="L2"> | Move the highlight up (on the tree picture: previous jewel socket) | Jump 10 rows up |
| <img src="docs/buttons/b.svg" height="24" alt="B"> | Pick the highlighted row, or turn an effect on or off | Go back one screen; on the first screen it closes the window (about 0.6 seconds) |

With the mouse: point at a row to highlight it, left click picks it, the wheel moves the highlight, right click goes
back (and closes the window on the first screen). The keyboard does nothing in the window.

**What it shows**

1. **Quick picks.** First a short list of the things most players want:
   - Ignore attribute requirements (Elegant Hubris, Caspiro)
   - Armour also stops elemental hits (Militant Faith, Maxarius)
   - Spell damage per power charge (Militant Faith, Dominus)
   - Mana turns into armour (Militant Faith, Avarius)
   - Life leech -> less physical damage (Lethal Pride, Kaom)
   - **More...** opens the full list (below).
2. **What do you want?** (from **More...**) The full list in plain words, grouped by jewel. Keystones come first,
   then the notable passives the jewels can give.
3. **A keystone:** the jewel and the name that gives it (for example Elegant Hubris, Caspiro), and "any seed works"
   because the keystone comes from the name, not the seed. Then the cheapest ones on trade right now, the steps to
   find it in the game's own **Trade Market** (see below), and a button **Open trade search (browser)** that opens the same
   search in your browser.
4. **A notable:** first a small passive tree picture: pick the jewel socket you will use (R2/L2 jump between the
   sockets). Then the list of effects of that jewel, with the one you picked already on; turn more on or off and
   pick **Find best seeds**. You get the best seeds for that socket (best first) with their trade prices, the
   in-game Trade Market steps, and **Open trade search (browser)**.
5. **Explain** (hold B on a jewel): what the name and the seed do, **Price on trade** (then **Open trade search (browser)**),
   and **What it does near a socket**: pick a socket on the tree picture and the window lists what this seed does
   to the passives around that socket.

**Buy it in the game (Trade Market)**

You don't need the browser. The window shows the steps for the game's own Trade Market, you do them yourself with
the controller (the app never presses anything in the game):

1. Open the Trade Market in the game and search for the jewel the window names (for example **Elegant Hubris**,
   a Timeless Jewel).
2. Add a stat filter and type the stat the window shows, for example `Commissioned # coins to commemorate Caspiro`.
   The window adds the filter type the market shows in brackets: timeless jewel stats are **(explicit)**.
3. Keystone ("any seed works"): leave the number box empty. Seed: put the seed number the window shows in both the
   min and the max box.
4. If the window says "Any name works", any of the names it lists is fine.
   Ahuana was renamed Mazcotl in patch 3.30: the window writes "Ahuana (newer jewels say Mazcotl)"; use the name
   the market's list shows.
5. Search.

**Open trade search (browser)** still opens the same search on the trade website in your browser, if you like that better.

Good to know:

- What closes the controller window by itself:
  - the window from the R2/L2 menu: when you leave the Inventory tab;
  - the Explain window from a jewel check (hold B): when the jewel's item box is gone (for example when you close
    the inventory or the stash, or move off the jewel), the same as the rare window. Leaving the Inventory tab
    does not close it, so it stays open in the stash;
  - the app checks about once a second and closes after 2 checks in a row;
  - both also close when you switch away from the game (alt-tab, or **Open trade search (browser)** opening the browser),
    when the game closes, or when the controller is gone. The mouse-only window (tray, or a jewel check without a
  controller) does not close by itself: right click on its first screen closes it, and an R2/L2 menu, a jewel check
  or a rare window takes its place.
- Only one search runs per pick, and the usual trade site limits apply ("trade busy, try again in N s").
- The window never covers the game's top menu bar, and the R2/L2 menu window opens right of the inventory grid,
  so the Inventory tab check keeps working.
- All the app's windows (also the jewel finder) show up in screen pictures, recordings and streams of your screen.
- If the data folder is missing or broken, the window says "timeless data missing" and the log says which folder
  it looked in.
- The Inventory tab check (R2/L2 menu) only knows the **controller** layout of the game (the top bar with the
  tabs). With the mouse/keyboard layout, use the tray **Jewel finder**.
- No Abyss jewels and nothing for Path of Exile 2.

## Settings (config file)

Tray icon -> **Open config** opens `config.json` in Notepad. The `_help` lines in the file explain each setting.

| Setting | Meaning |
|---|---|
| `pad_enabled` | `true` (default) = hold a controller button to check a price. `false` = keyboard key only. |
| `pad_button` | The controller button: `B` (default), `A`, `X`, `Y`, `LB`, `RB`, `BACK`, `START`, `LS`, `RS`, `DPAD_UP`, `DPAD_DOWN`, `DPAD_LEFT`, `DPAD_RIGHT`. |
| `pad_hold_ms` | How long to hold it, in milliseconds: `500` (default) = half a second. Allowed 100 to 5000. |
| `hotkey` | Optional second way: the key your grip sends: `F13` (default), `F14`...`F24`, `Insert`, `Delete`, `Home`, `End`, `Page Up`, `Page Down`, `Pause`, `Scroll Lock`, `Numpad 0`...`Numpad 9`, `Numpad /`, `Numpad *`, `Numpad -`, `Numpad +`, `Numpad .` |
| `league` | `null` = find the current league by itself. Or a name in quotes, like `"Hardcore Covens"`. |
| `popup_seconds` | How long the price box stays (seconds). |
| `debug_save_captures` | `true` = save the last item picture and the text that was read (see below). |

An older config file without the `pad_` lines works too: the defaults (hold B for 500 ms) are used, and the app
does not change your file. To change them, add the lines yourself after the first `{`, for example
`"pad_enabled": true,` `"pad_button": "B",` and `"pad_hold_ms": 500,` (each with a comma at the end).

After editing: save, then quit the app (tray -> **Quit**) and start it again.
If the file has a mistake, the app uses the default settings and writes why in the log. It never writes over a
file with a mistake, so your edits stay there for you to fix. Saving as UTF-8 (Notepad's default) or "Unicode" both work.

The last league the app found is kept in `state.json` next to the config (used when the internet is down at start).
If the league could not be found at start, the app tries again on a button press, at most every 5 minutes.

## Tray menu

- **Jewel finder** - opens the timeless jewel finder for the mouse (see above).
- **Send F13 in 5 s** - only for the optional grip key (see above). Open the Steam picker first.
- **Save last capture** - when ticked, each button press saves `last-capture.png` (the item box) and
  `last-capture.txt` (what was read) next to the log. Only the last press is kept (a B hold with no item box
  saves nothing, so it does not overwrite it). Handy for bug reports.
- **Open log** / **Open config**
- **Quit**

## What it can't do

- Only **Path of Exile 1**. Path of Exile 2 is ignored on purpose.
- The trigger key is only taken while the game window is the active (front) window. When you alt-tab to
  another app, the key works there as normal again (so a fallback key like Insert or Delete is not blocked).
- It only works while the game window is the active window, and the game must run in **windowed** or
  **borderless (windowed fullscreen)** mode. In true exclusive fullscreen the price box can't show over the game.
- It does not see links or sockets on the controller item box, so unique prices are for the normal item;
  if a 5-link or 6-link price exists it is shown as an extra line.
- Rare prices are a rough guide: the search uses the main stats only.
- It needs an internet connection for prices (poe.ninja and the trade site).
- Windows only. The screen text reader needs the English (United States) language pack for Windows text
  recognition, which most English Windows installs already have.
- It does not use your account and you don't need to log in. It never shows seller names.

## Credits

- Font: Fontin by Jos Buivenga (exljbris.com), free font, built into the app.
- Timeless jewel data and passive tree: from [Path of Building Community](https://github.com/PathOfBuildingCommunity/PathOfBuilding)
  (MIT license, see `data\timeless\POB_LICENSE.md`). Game data (c) Grinding Gear Games.
- Not made by or connected to Grinding Gear Games. The game pictures in `samples` and the currency icons are theirs.

## License

MIT, see [LICENSE](LICENSE). The font, the game data and the pictures above keep their own terms.
