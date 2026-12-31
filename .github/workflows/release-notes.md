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

<!-- These are the changes of 0.2.3. Replace them for the next version. -->

- **Honest about lost time.** Over a damaged part of a recording the picture stands still. DATfix
  used to count that time as recovered, so a 10-second file with 2 lost seconds said "10 s
  recovered". It now counts only the time that is really back. A partly recovered file also no
  longer counts as recovered in the bar at the bottom.

## Known limits

- **H.264 recordings are not tested yet.** We have no real Canon `.DAT` in H.264, so we cannot
  promise that a repair works.
- **25p and 50p are tested only on files we made** from healthy EOS R5 clips. We have not had a
  real interrupted recording at these rates.

Do you have such a file? [See which samples help](https://lelanddutcher.github.io/dat-file-repair/samples-needed/).
Your original `.DAT` is never changed, so it is safe to try.
