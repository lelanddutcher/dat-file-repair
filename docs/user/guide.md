# DATfix user guide: how to repair a Canon `.DAT` file

**Your Canon camera left a `.DAT` file instead of an `.MP4` because the recording was cut off: the
battery died, the card was removed, or the camera stopped with an error such as Err 70.** DATfix
repairs that `.DAT` into a new `.MP4` you can play and edit, on your own computer, with no
re-encoding.

Your `.DAT` is only read. DATfix never changes or deletes it. DATfix is verified on the Canon EOS
R5 Mark II, EOS R5 and EOS R3. The [supported cameras](../../README.md#supported-cameras) table
lists each mode and what it was tested with.

This guide covers:

1. [Before you start](#before-you-start)
2. [Repair with the app](#repair-with-the-app)
3. [Repair with the command line](#repair-with-the-command-line)
4. [Recover a 0-byte or missing `.DAT`](#recover-a-0-byte-or-missing-dat)
5. [The recording date](#the-recording-date)
6. [Troubleshooting](#troubleshooting)
7. [Common questions](#common-questions)

## Before you start

- **Copy the card to your computer.** Copy the whole card folder, not only the `.DAT`. The healthy
  clips next to it can help the repair. Reading from the internal drive is faster and safer than
  reading from the card.
- **Keep the card as it is** until your video is back. Do not record on it or format it.
- **Check free space.** The repaired video is about as big as the `.DAT`.

Where to find the `.DAT`: in the folder where the camera saves its clips, usually under `DCIM`
(for example `DCIM/100CANON/`), or under `XFVC` for XF-HEVC S recordings. The name looks like the
camera's normal clips, for example `MVI_1234.DAT` or `A_0012C345H250101_120000AB.DAT`.

## Repair with the app

The app works on a **job**: every `.DAT` you drop in at one time, repaired together. It shows the
job in two views of the same files:

- **Strips** (the default): each recording is a bar as long as the recording. After the repair, a
  hatched part on a bar is a **lost span**: time that could not be brought back.
- **List**: a table you can sort by name, folder, camera, size, length or status.

Both views share the filter box, the status chips and the selection. Click a recording to open
the **inspector** on the right: what DATfix found, the settings it uses, the result, and a log.
When you drop a single `.DAT`, the app shows one large panel for it instead.

### 1. Add the files

Open DATfix. Drop `.DAT` files or whole folders into the window, or click **Choose folder** or
**Choose files**. DATfix searches dropped folders all the way down, so you can drop a copy of a
whole card or a folder of shoots.

![The DATfix window with the drop card and a "Recover from a memory card" button](img/01-drop-zone.png)

If the `.DAT` is 0 bytes, missing or deleted, click **Recover from a memory card** instead. See
[Recover a 0-byte or missing `.DAT`](#recover-a-0-byte-or-missing-dat).

DATfix reads each file, which takes a few seconds per file. Each recording then shows one
status:

- **Ready**: DATfix found the decoder settings and can repair it.
- **Needs clip**: DATfix's built-in settings do not match this recording, and no healthy clip
  next to it matches either. Add a healthy clip (step 2).
- **Unsupported**: the file is not a Canon camera `.DAT`, or it holds no recording.

The header shows how many recordings, folders and cameras the job has. The left column lists the
folders. Recordings are grouped by camera; **Folder** and **Flat** change the grouping.

![A job of ten .DAT files from three cards, ready to repair](img/02-ready.png)

### 2. Video settings

DATfix needs the camera's decoder settings to rebuild the video. It finds them by itself:

1. a healthy clip from the same camera next to the `.DAT` (or anywhere on the card, when the
   `.DAT` is on a camera card), when one fits every track;
2. otherwise DATfix's built-in settings for your camera and mode.

The inspector says which one it chose, for example "Using built-in settings for Canon EOS R5
Mark II, 4K 59.94p".

When a recording **Needs clip**, its camera group shows a clip slot. Click it and choose one
healthy `.MP4` from the same camera, recorded with the same resolution, frame rate and sound
settings. A clip shot just before or after is best. DATfix reads the group's recordings again with
that clip. A clip you choose always wins over the built-in settings.

### 3. Repair

By default each repaired video goes next to its `.DAT`, named `<name>_repaired.mp4`. DATfix never
replaces an existing file; it names the next one `<name>_repaired-2.mp4`, then `-3` and so on.
Click **Save to** in the footer to put them all in one folder instead, and to choose how many
repairs run at once (1 to 4).

DATfix saves in your `Movies/DATfix` folder (`Videos/DATfix` on Windows), or in the folder you
chose, when a `.DAT`'s own folder cannot take the file. A one-line note says why:

- the `.DAT` is on the camera's memory card (DATfix never writes to the card it is rescuing);
- the folder is read-only;
- the drive is FAT32 and the video is 4 GB or larger;
- the drive does not have enough free space.

Click **Repair**. Each recording shows its own progress, and the footer shows the whole job's.
**Pause** lets the repairs in work finish and starts no new one. **Stop** stops them all; a
stopped repair leaves no partial file behind. Repairs run at low priority, so the computer stays
usable.

![Repairs in progress: some recovered, two repairing, the rest waiting](img/03-repairing.png)

After each repair DATfix checks the new file with its own copy of FFmpeg: it decodes the video,
counts the frames, and gives a score out of 1000 (in the inspector). Each recording ends with one
status:

- **Recovered**: everything the `.DAT` holds is in the new file. "ends early" means the camera
  stopped before it finished the last half second; that moment was never saved.
- **Partly**: part of the recording was damaged or could not be read. The hatched span on the
  strip shows where; the picture holds still and the sound is silent over it.
- **Failed**: the repaired file did not pass the checks. Try a healthy clip from the same camera.

![The finished job in the Strips view](img/04-done.png)

![The same job in the List view](img/05-done-list.png)

Click **Show in Finder** (macOS) or **Show in Explorer** (Windows) to find the files.
**Report CSV** saves one line per recording. **New job** clears the list; the files stay where
they are.

If DATfix or your computer stops in the middle of a job, DATfix opens the same job the next time,
paused. The recordings that were repairing start again when you click **Resume**; their unfinished
files are deleted first.

Rotation and keeping the reference clip's camera metadata are not in the app yet. Use the
command line for them (`--rotate`, `--keep-reference-metadata`).

### Updates

From version 0.2.0 the app keeps itself up to date:

- **Check for Updates…** looks for a new version now. On a Mac it is in the **DATfix** menu; on
  Windows, in the **Help** menu.
- **Check for Updates Automatically** (on at first) checks once a day. Click it to turn the daily
  check off or on.

When a new version is out, a window shows what changed and offers to install it. DATfix checks
each update against its signing key before it installs it, then starts the new version. On
Windows, choose **Install update**; the installer runs and DATfix opens again. DATfix does not
quit for an update while it is repairing files (Windows). On a Mac, finish or pause the job first.

The update check is the app's only network request. If you have version 0.1.0, which has no
updater, download the latest version once from the
[releases page](https://github.com/lelanddutcher/dat-file-repair/releases/latest).

## Repair with the command line

The command is `datfix`. Each command prints plain words first and the technical detail below.
Add `--json` to any command for newline-delimited JSON events.

### See what is in a `.DAT`

```sh
datfix inspect MVI_1234.DAT
```

It lists the streams, the sample counts, an estimate of the duration and whether the file is cut
off.

### Repair

```sh
datfix repair MVI_1234.DAT
```

This writes `MVI_1234_repaired.MP4` in the current folder. Without a reference option, DATfix
first tries the clips in the `.DAT`'s own folder, then its built-in settings.

| Option | What it does |
|---|---|
| `--reference <clip.MP4>` | Use this healthy clip from the same camera. It always wins over the built-in settings. |
| `--reference-dir <folder>` | Search this folder, 3 levels deep, for a matching camera-original clip. Re-encoded files are skipped. |
| `--builtin` | Use the built-in settings only. |
| `-o, --output <file>` | Where to write the MP4. |
| `--force` | Replace the output file if it exists. |
| `--rotate <degrees>` | Turn the picture clockwise when it plays: 0, 90, 180 or 270. Default: the reference clip's orientation (upright with the built-in settings). |
| `--keep-reference-metadata` | Copy the reference clip's own metadata (thumbnail, serial numbers, owner, dates, location). Off by default. |
| `--stop-on-read-error` | Stop at the first unreadable part of a failing card instead of skipping it. |

Examples:

```sh
datfix repair MVI_1234.DAT --reference MVI_1233.MP4 -o ~/Movies/ceremony.MP4
datfix repair A_0012C345.DAT --reference-dir /Volumes/EOS_DIGITAL
```

### List the built-in settings

```sh
datfix profiles
```

Each profile holds decoder settings only: no video, thumbnails or location data.
`datfix profiles harvest <folder>` builds a new set from your own healthy camera clips.

### Remove leftovers from a stopped repair

```sh
datfix clean            # list hidden unfinished files in the current folder
datfix clean ~/Movies --yes   # delete them
```

## Recover a 0-byte or missing `.DAT`

A `.DAT` of 0 bytes holds no video, and some cards show no `.DAT` at all after a cut. The
recording is often still on the card, outside any file. DATfix can search the whole card and find
it by its content. The app and the command line (`datfix scan`) do the same search.

### 1. Stop using the card

Do not record on it, format it, or let the computer or camera "repair" it. Each write can overwrite
your video.

### 2. Search the card with the app

Click **Recover from a memory card** on the first screen, or **Card recovery** in the title bar.
DATfix lists the memory cards your computer sees.

- **Scan the card**: DATfix reads the whole card and searches it.
- **Image, then scan…**: when reading the whole card needs an administrator password (on a Mac,
  usually), DATfix first copies the card into one image file in a folder you choose (not on the
  card), then searches the copy.
- **Choose a card image…**: a raw image you already made (`.img`, `.dmg`, `.dd`).

Nothing is ever written to the card.

![The Recover from a memory card screen](img/08-card-choose.png)

DATfix then shows what it found:

- the **card map**: a bar that stands for the whole card, from its first byte to its last. Each
  mark shows **where** a recording sits on the card, not how big it is. Point at a mark or a row
  to see which is which;
- one row for each recording: the name it had on the card (when the card's file list still knows
  it), its folder, the camera, its length, a badge (**Deleted**, **0-byte** or **On card**) and
  its position on the card ("at 6.4 GB").

Every recording starts checked. Uncheck the ones you do not want. **Save to** in the footer picks
the folder for the rescued recordings; the default is a new folder in `Movies/DATfix`. A folder
on a camera card is refused. Click **Rescue N recordings**. DATfix copies each recording off the
card, together with finished clips from the same card for the video settings, and adds the copies
to the job. Then repair them as in [Repair with the app](#repair-with-the-app).

![Scan results: the card map and three recordings, one deleted and one 0-byte](img/09-card-results.png)

A recording keeps its original name, also when its card entry has 0 bytes: DATfix matches the
entry by the start time in its name (or its creation time) against the recording's timecode. The
repaired video then gets its date from that name or from the card's file list, not from the time
of the scan.

### 3. Or use the command line

Make a raw image first. The scan only reads, but an image protects you if the card fails during a
second read.

**macOS, Disk Utility:**

1. Insert the card. In Disk Utility, choose **View > Show All Devices**.
2. Select the card **device** (the top line, not the volume under it).
3. Choose **File > New Image > Image from "…"**.
4. Set **Format** to **DVD/CD master** (or **read/write**). Compressed images do not work.
5. Save it to a drive with enough free space (as large as the card).

**macOS, Terminal:**

```sh
diskutil list                                 # find the card, for example disk4
diskutil unmountDisk disk4
sudo dd if=/dev/rdisk4 of=card.img bs=4m status=progress
```

Check the disk number twice. `dd` reads from `if=` and writes to `of=`.

**Windows:** use a raw imaging tool, for example HDD Raw Copy, or `dd` in Git Bash. The card is a
device such as `\\.\PhysicalDrive2`. Save a raw image (`.img`), not a compressed one.

**Linux:** `sudo dd if=/dev/sdX of=card.img bs=4M status=progress conv=noerror,sync`. For a
failing card, use `ddrescue`.

Then scan the image:

```sh
datfix scan card.img                          # report only
datfix scan card.img -o recovered             # save each recording as a .DAT
datfix scan card.img -o recovered --repair    # also repair each one to an MP4
```

Saved recordings keep their name from the card (`MVI_1234.DAT`) when it is known. Otherwise, or
when two recordings would get the same name, they are named `recovered_<offset>.DAT`.

`--repair` uses finished clips from the same card as references, then the built-in settings.

| Option | What it does |
|---|---|
| `--clips` | Also save every finished Canon clip found, including deleted ones. |
| `--fragments` | Also save pieces of recordings whose start is gone. |
| `--no-stitch` | Do not join recordings that the card split into pieces. |

`<offset>` in a file name is the byte position on the card where the recording starts.

The scan finds a recording only while its data has not been overwritten. It cannot find recordings
from the EOS R or M50 Mark II. It reads raw images and exFAT/FAT32 cards; convert a compressed
`.dmg` first with `hdiutil convert -format UDTO in.dmg -o out`. Full details:
[card scanning](../format/card-carving.md).

If DATfix finds nothing, a general recovery tool such as [PhotoRec](https://www.cgsecurity.org)
may still help. Open the `.DAT` or `.MP4` files it finds in DATfix.

## The recording date

A repaired file carries the time the recording started, so editors and photo apps sort it
correctly. A `.DAT` holds no date of its own, so DATfix takes it from the first of these that it
has. The inspector's result (and the command line's `recorded:` line) say which one:

| Details says | Where the time comes from |
|---|---|
| Recording time from the file name | A Canon file name that holds the date and time, such as `A_0012C345H250101_120000AB.DAT` (1 January 2025, 12:00:00). |
| Recording time from the memory card's list of files | Card recovery only: the time the camera created the file, from the card's file list. |
| Recording time from the camera's timecode, with the date from the file's date | The timecode gives the time of day; the `.DAT`'s own file date gives the day. |
| Recording time estimated from the file's date | The time the `.DAT` was last saved, minus the recording's length. |
| Recording time unknown | Nothing gives a time. Set the date in your editor. |

A camera with a wrong clock, or a timecode preset to another value, gives a wrong date. A `.DAT`
copied with a tool that does not keep file dates also loses the day. Fix the date in your editor.

## Troubleshooting

In the app, a recording's problem shows in its row (the status and one line) and in the
inspector: the title, what happened, and what to do. The inspector's **Log** tab has a
**Copy details** button that copies the technical text for a bug report. The command line prints
the same words.

### This .DAT file is empty

The `.DAT` holds no recording data. The camera created the file but never saved the video into it.
Its row shows **Unsupported**. Follow
[Recover a 0-byte or missing `.DAT`](#recover-a-0-byte-or-missing-dat).

### DATfix can't read this recording yet

The video settings fit, but the camera arranged the video inside the `.DAT` in a way DATfix does
not understand yet. This is a gap in DATfix, not a problem with your clip, so another clip will not
help. Keep the `.DAT` unchanged. Open the
[report form](https://github.com/lelanddutcher/dat-file-repair/issues/new?template=unreadable-recording.yml)
and paste the text from **Copy details** in the inspector's Log tab.

### This file can't be repaired

The file has no Canon recovery index. Check that it is the `.DAT` from a Canon camera card, and
that it copied completely.

### This isn't a Canon camera .DAT

The file is from a Video CD, a DVD recorder or another device. These `.dat` files are not broken.
Open them in VLC, or rename an MPEG one to `.mpg`.

### This camera's .DAT can't be repaired yet

The file comes from a Canon camera that writes no recovery index, such as the EOS R or M50 Mark II.
Keep the `.DAT` unchanged and
[share a sample](https://github.com/lelanddutcher/dat-file-repair/issues/new/choose) so a later
version can support it.

### No built-in settings fit this recording

DATfix has no built-in settings for this mode. Choose one clip that plays normally, from the same
camera, with the same resolution, frame rate and sound settings. Then please send a camera report so
the next version includes this mode.

### DATfix needs a healthy clip to be sure

More than one set of built-in settings fits, and the video alone cannot tell which is right.
Choose a healthy clip from the same camera and mode.

### The clip doesn't match this .DAT

The clip was recorded with different settings. The screen lists each difference. Choose another
clip from the same camera and mode, or repair without a clip.

Some differences come from a check that can be wrong: the frame rate and the recording mode. When
a recording has no uncompressed sound, DATfix can only estimate its frame rate. If you know the
clip was recorded on the same camera in the same mode, use it anyway: in the app, press **Use
this clip anyway**; on the command line, add `--use-anyway` to `--reference`. DATfix still checks
every frame against the clip. The report warns when the sound and picture lengths disagree, which
is how a wrong frame rate shows.

If the clip still does not fit when you use it anyway, DATfix says "Even used anyway, this clip
does not fit". The clip was recorded in another mode (for example 50p for a 25p recording), and
using it would give a file that plays at the wrong speed. Choose a clip from the same mode.

A short recording with compressed sound can show two frame rates, for example "29.97p or 30p".
Its sound is too short to tell them apart. A clip at either rate is accepted.

### No matching clip found / None of your clips passed DATfix's check

None of the clips in the folder passed DATfix's check. The screen lists why each one was skipped.
Choose a clip from the same camera and mode, or use the built-in settings. If you are sure a clip
matches, use it anyway (see above) and please report it: the check may be wrong for your mode.

### The healthy clip can't be read

The clip does not open as a video. It may be damaged or still copying. Choose a clip that plays.

### A file with that name already exists / That would overwrite the original

DATfix never replaces files and never writes to the `.DAT`. Choose another name or folder.

### The save folder is gone

The save folder was removed or the drive was disconnected. Choose another place to save.

### Not enough free space / The disk is full

The repaired video needs about as much space as the `.DAT`. Free up space or save to another
drive. If the disk filled during the write, DATfix removed the partial file.

### No permission

DATfix cannot read or write in that place. A locked card or a read-only folder causes this. Choose
another folder. On a Mac, check **System Settings > Privacy & Security > Files and Folders**.

### File not found

The card or drive was removed. Reconnect it and add the file again.

### The file ended early

The file is shorter than expected. It may still be copying. Wait for the copy to finish.

### The card or disk reported a read error

Part of the file could not be read. Copy the `.DAT` to your computer's internal drive first (a
card recovery tool can help), then repair the copy.

### A disk error stopped the job

The operating system reported a read or write error. Check that the card or drive is connected and
has free space, then try again.

### This is a folder

You dropped a folder where DATfix expected a `.DAT`. Drop the `.DAT` itself, or use
**Choose the card folder**.

### No .DAT files were found there

The folder you chose has no `.DAT` files. A `.DAT` is what a Canon camera leaves when a recording is
cut off. If the card shows none, see [Recover a 0-byte or missing `.DAT`](#recover-a-0-byte-or-missing-dat).

### Stopped

You stopped the repair. No partial file was left. Press **Repair** to start again.

### Something went wrong inside DATfix

This is a bug. Click **Copy details** in the inspector's Log tab and paste the text into a
[bug report](https://github.com/lelanddutcher/dat-file-repair/issues/new/choose).

### The repaired file shows the wrong date

See [The recording date](#the-recording-date) for where the date comes from. The inspector's
result says which source DATfix used. DATfix never copies the reference clip's dates, thumbnail,
serial numbers or location unless you pass `--keep-reference-metadata` on the command line.

## Common questions

### How do I open a `.DAT` file from my Canon camera?

You cannot open it directly. Repair it with DATfix, then open the new `.MP4`. Renaming the `.DAT`
to `.MP4` does not work, because the file's index is missing.

### My battery died while recording. Can I get the video back?

Usually yes. The `.DAT` holds everything up to the cut. DATfix leaves out only the unfinished last
moment, which is under one second.

### I removed the card while recording. What now?

Put the card in your computer and look for the `.DAT`. If it has a size, repair it. If it is
0 bytes or missing, follow [Recover a 0-byte or missing `.DAT`](#recover-a-0-byte-or-missing-dat).
Do not record on the card until your video is back.

### Does DATfix upload my video?

No. It runs on your computer and works without an internet connection. The app's only network request is a check for a new version.

### Is DATfix free?

Yes. It is free and open source under the MIT license, with no trial, watermark or size limit.

### Which editors open the repaired file?

Repaired files open in QuickTime and DaVinci Resolve 21.2 with all tracks and the camera's
timecode. Premiere Pro and Final Cut Pro are not tested yet.

Not affiliated with or endorsed by Canon Inc. Canon and EOS are trademarks of Canon Inc.
