"""Adds one release to the update feed, docs/appcast.xml (docs/dev/releasing.md, "Updates").

The feed is a Sparkle appcast: an RSS file that Sparkle (macOS) and WinSparkle (Windows) read.
Each release gets two <item>s, one per system, because each library skips items whose
enclosure names another system (sparkle:os). The enclosures point at the GitHub Release assets
and carry their EdDSA signatures from Sparkle's `sign_update`.

Usage (run by scripts/release-local.sh):
  python3 -I scripts/appcast.py <appcast.xml> <version> <min-macos> \
      <mac-archive> <mac-sign_update-output> <win-setup> <win-sign_update-output>

A `sign_update` output looks like: sparkle:edSignature="…" length="…"
An item with the same version is replaced, so a rerun does not add a duplicate.
DATFIX_APPCAST_BASE replaces the download folder URL (a local test server).
"""

import os
import re
import sys
from email.utils import formatdate
from xml.sax.saxutils import quoteattr

REPO = "https://github.com/lelanddutcher/dat-file-repair"
SPARKLE_NS = "http://www.andymatuschak.org/xml-namespaces/sparkle"
EMPTY = f"""<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="{SPARKLE_NS}">
  <channel>
    <title>DATfix</title>
    <link>{REPO}</link>
    <description>Updates for DATfix, the free Canon .DAT repair app.</description>
    <language>en</language>
  </channel>
</rss>
"""


def parse_sig(text):
    sig = re.search(r'sparkle:edSignature="([^"]+)"', text)
    length = re.search(r'length="(\d+)"', text)
    if not sig or not length:
        sys.exit(f"cannot read a signature and length from: {text!r}")
    return sig.group(1), length.group(1)


def item(version, min_macos, asset, sig_text, os_name, extra=""):
    sig, length = parse_sig(sig_text)
    base = os.environ.get("DATFIX_APPCAST_BASE") or f"{REPO}/releases/download/v{version}"
    url = f"{base.rstrip('/')}/{os.path.basename(asset)}"
    min_sys = (
        f"\n      <sparkle:minimumSystemVersion>{min_macos}</sparkle:minimumSystemVersion>"
        if os_name == "macos"
        else ""
    )
    return f"""    <item>
      <title>DATfix {version}</title>
      <pubDate>{formatdate(usegmt=True)}</pubDate>
      <sparkle:version>{version}</sparkle:version>
      <sparkle:shortVersionString>{version}</sparkle:shortVersionString>{min_sys}
      <sparkle:releaseNotesLink>{REPO}/releases/tag/v{version}</sparkle:releaseNotesLink>
      <enclosure url={quoteattr(url)} sparkle:os="{os_name}"{extra}
        length="{length}" type="application/octet-stream"
        sparkle:edSignature="{sig}"/>
    </item>
"""


def main():
    if len(sys.argv) != 8:
        sys.exit(__doc__)
    path, version, min_macos, mac, mac_sig, win, win_sig = sys.argv[1:]
    feed = open(path, encoding="utf-8").read() if os.path.exists(path) else EMPTY
    # Drop an earlier copy of this version.
    feed = re.sub(
        r"    <item>\n(?:(?!</item>).)*?<sparkle:version>"
        + re.escape(version)
        + r"</sparkle:version>.*?</item>\n",
        "",
        feed,
        flags=re.S,
    )
    new = item(version, min_macos, mac, mac_sig, "macos") + item(
        version,
        min_macos,
        win,
        win_sig,
        "windows-x64",
        # The NSIS installer: /P shows progress without questions, /R starts the app after.
        ' sparkle:installerArguments="/P /R"',
    )
    marker = "  </channel>"
    first = feed.find("    <item>")
    at = first if first >= 0 else feed.index(marker)
    feed = feed[:at] + new + feed[at:]
    open(path, "w", encoding="utf-8").write(feed)
    print(f"{path}: added DATfix {version} (macOS and Windows)")


if __name__ == "__main__":
    main()
