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

- **The check after a repair is much faster.** DATfix plays through every repaired video to make
  sure it is complete. One part of that check used only one processor core, so the percentage could
  stand still for a long time on 4K video. It now uses all of them. On our 36-core test Mac, a
  3-second 4K clip is now repaired and checked in 4 seconds instead of 28. Computers with fewer cores
  gain less.
- **Correct timecode at 23.976p.** When your healthy clip has no timecode that DATfix can copy,
  DATfix makes the timecode itself. At 23.976p it used a counting mode ("drop-frame") that does not
  exist at that rate, so editing programs could show a wrong timecode. That is fixed. Picture and
  sound were never affected.
- **Fewer requests for a healthy clip.** When several of the built-in settings fit a recording, the
  app now tries them and picks the one that plays.
- **Clearer messages** when your computer does not let DATfix open a file, when a drive does not
  answer in time, and when the clip you chose is a type that DATfix cannot use.
- **Safer with damaged files.** We fed the repair engine large numbers of deliberately broken files
  and fixed what we found. A badly damaged file can no longer make DATfix crash or use up your
  computer's memory in those ways.
- **More private.** The small temporary file that DATfix makes while it checks a healthy clip is now
  in a folder that only your user account can open. DATfix deletes it afterwards, as before.
- **Tidier picture of the recording.** When the missing end is short, its label no longer shows as
  half a word.

## Known limits

- **H.264 recordings are not tested yet.** We have no real Canon `.DAT` in H.264, so we cannot
  promise that a repair works.
- **25p and 50p are tested only on files we made** from healthy EOS R5 clips. We have not had a
  real interrupted recording at these rates.

Do you have such a file? [See which samples help](https://lelanddutcher.github.io/dat-file-repair/samples-needed/).
Your original `.DAT` is never changed, so it is safe to try.
