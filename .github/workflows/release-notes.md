DATfix {{VERSION}} repairs the `.DAT` file a Canon camera leaves on the card when a recording is
cut off, and turns it into a playable MP4. Free and open source (MIT).

## Download

| You have | Download |
|---|---|
| Mac (Apple silicon or Intel) | `DATfix_{{VERSION}}_macos_universal.dmg` |
| Windows 10 or 11 (64-bit) | `DATfix_{{VERSION}}_windows_x64-setup.exe` |
| Command line, Mac (Apple silicon) | `datfix-cli-{{VERSION}}-aarch64-apple-darwin.tar.gz` |
| Command line, Mac (Intel) | `datfix-cli-{{VERSION}}-x86_64-apple-darwin.tar.gz` |
| Command line, Windows | `datfix-cli-{{VERSION}}-x86_64-pc-windows-msvc.zip` |

`SHA256SUMS.txt` lists a checksum for each file. Check a download with
`shasum -a 256 -c SHA256SUMS.txt --ignore-missing` (macOS) or
`Get-FileHash <file> -Algorithm SHA256` (Windows).

The Mac app is signed with an Apple Developer ID and notarized by Apple, so it opens normally.
The Windows installers are not code-signed yet: SmartScreen may warn about an unknown publisher.
Choose **More info**, then **Run anyway**.

`DATfix_{{VERSION}}_macos_universal.app.zip` is the same Mac app, for the built-in updater. You do
not need to download it.

**Updates.** DATfix 0.2.0 and later check for updates once a day (turn it off with **Check for
Updates Automatically**) and on **Check for Updates…**. If you have DATfix 0.1.0, which has no
updater, download this version once by hand. The update check is the app's only network request.

{{CAMERAS}}

See the [README](https://github.com/lelanddutcher/dat-file-repair/blob/{{TAG}}/README.md#supported-cameras)
for what each status means, and the
[user guide](https://github.com/lelanddutcher/dat-file-repair/blob/{{TAG}}/docs/user/guide.md) for
step-by-step use.

## Changes

<!-- These are the changes of 0.2.2. Replace them for the next version. -->

- **Correct timecode mode for 23.976p.** When DATfix has to build the timecode track itself (your
  healthy clip has none that fits), it marked 23.976p timecode as drop-frame, a mode that does not
  exist at that rate. Editing programs could then show a wrong timecode. DATfix now copies the mode
  from your healthy clip. At 29.97p, 59.94p and 119.88p without such a clip it still writes
  drop-frame, and the report says that this is an assumption. Picture and sound were never affected.
- **Clearer messages** when the system does not let DATfix open a file, when a drive does not answer
  in time, and when the file given as the healthy clip is an MXF or MPEG transport stream.
- **Built-in settings are chosen more often without a healthy clip.** When several fit a recording,
  the app now lets its bundled ffmpeg decide.
- **Under the hood:** the Canon repair engine is now a library of its own, so that FootageFix, our
  general repair app, can use the same code. Repairs of the test recordings are byte for byte the same as before.
