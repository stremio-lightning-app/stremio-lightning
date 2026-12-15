# Stremio Lightning

A native desktop Stremio client, built on `stremio-core`. This is the language used to talk about titles, their playable entries, and the sources those entries can be watched from.

## Language

**Details Screen**:
The screen for one title: its description, and either the Episodes to choose from or the Streams of the chosen Video.
_Avoid_: Meta preview, meta details, detail page

**Video**:
One playable entry in a title's catalogue — an Episode of a series, or the single entry for a film.
_Avoid_: Item, media, episode (when a film is meant)

**Episode**:
A Video belonging to a series.
_Avoid_: Video (when a series is meant)

**Season**:
A numbered group of Episodes. Season 0 holds the Specials.
_Avoid_: Series, volume

**Special**:
A Video in season 0, labelled SPECIAL and ordered after every numbered season.
_Avoid_: Extra, bonus, season-0 episode

**Episode Picker**:
The season selector and Episode list on the Details Screen.
_Avoid_: Video list, seasons bar, episode selector

**Streams List**:
The sources the addons offer for the chosen Video.
_Avoid_: Sources, links, results

**Next Video**:
The Video that follows a given Video in the title itself — unreleased Videos are skipped, the last Episode of a season continues into the next season, and the last Episode of the final season has no Next Video.
_Avoid_: Upcoming, following episode

**Previous Video**:
The **Video** that precedes a given **Video** in the title itself — unreleased **Videos** are skipped, the first **Episode** of a numbered **Season** continues back into the previous **Season**, **Specials** stay separate from numbered **Seasons**, and the first **Episode** of the first numbered **Season** has no **Previous Video**.
_Avoid_: Prior episode, last episode

**Next Episode**:
The label and control for moving to the Next Video.
_Avoid_: Next video (as a label)

**Picture-in-Picture**:
A compact, borderless player mode that shrinks the app window onto the video and floats it over other windows while playing. Short form: PiP.
_Avoid_: Mini player, floating window, popout player

**Always on Top**:
A window pinning state that keeps the normal app window above other windows without shrinking or hiding its frame.
_Avoid_: Pin window, stay on top, PiP (when the full window is meant)

**Media Session**:
The operating system's active playback surface (hardware media keys, desktop media controls, and lock-screen overlay) bound to the currently open **Video**.
_Avoid_: Now Playing (as a cross-platform name), MPRIS (as a cross-platform name), SMTC (as a cross-platform name)

**Cast Device**:
A discovered Chromecast or DLNA renderer on the local network that can play a **Video** remotely.
_Avoid_: Receiver, target, sink, chromecast (as a generic)

**Cast Session**:
An active connection between Stremio Lightning and a **Cast Device** that controls remote playback of a **Video**.
_Avoid_: Casting mode, remote session, mirror session
