// Extract the matching `## [X.Y.Z]` section from CHANGELOG.md and append the
// shared Linux/Windows install footer for GitHub Releases.
import { randomBytes } from "node:crypto";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";

const raw = process.env.RELEASE_TAG ?? "";
const version = raw.replace(/^v/, "").trim();
const changelogPath = process.env.CHANGELOG_PATH ?? "CHANGELOG.md";

const FOOTER = `**Linux:** \`.deb\`, \`.AppImage\` and an Arch Linux package
(\`.pkg.tar.zst\`, install with \`sudo pacman -U <file>\`). All use
your distribution's GStreamer packages — install
\`gstreamer1.0-plugins-base gstreamer1.0-plugins-good
gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly
gstreamer1.0-libav gstreamer1.0-pulseaudio\` (Debian/Ubuntu) or the
equivalent for your distro (e.g. \`gst-plugins-good
gst-plugins-bad gst-libav\` on Arch).

**Windows:** NSIS installer (\`.exe\`) and a portable \`.zip\`.
Windows 10/11 with the WebView2 runtime is required. The GStreamer
runtime is bundled; media keys use MPRIS on Linux and SMTC on
Windows.

Existing installs can update in-app from Settings (Windows
installer and Linux AppImage). The portable \`.zip\`, \`.deb\` and
Arch package update manually.`;

function extractSection(markdown, targetVersion) {
  if (!targetVersion) return "";
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const header = `## [${targetVersion}]`;
  const start = lines.findIndex((line) => line.trim() === header);
  if (start === -1) return "";

  const collected = [];
  for (let i = start + 1; i < lines.length; i++) {
    if (lines[i].startsWith("## ")) break;
    collected.push(lines[i]);
  }
  return collected.join("\n").trim();
}

const changelog = readFileSync(changelogPath, "utf8");
const notes = extractSection(changelog, version);

if (!notes) {
  console.error(
    `No "## [${version}]" section found in ${changelogPath}; using fallback intro.`,
  );
}

const intro =
  notes || "See CHANGELOG.md at the tagged version for full release notes.";
const body = `${intro}\n\n${FOOTER}\n`;

if (process.env.RELEASE_NOTES_OUT) {
  writeFileSync(process.env.RELEASE_NOTES_OUT, body, "utf8");
}

if (process.env.GITHUB_OUTPUT) {
  const delimiter = `HUSH_RELEASE_BODY_${randomBytes(12).toString("hex")}`;
  appendFileSync(
    process.env.GITHUB_OUTPUT,
    `body<<${delimiter}\n${body}\n${delimiter}\n`,
    "utf8",
  );
}

if (!process.env.RELEASE_NOTES_OUT && !process.env.GITHUB_OUTPUT) {
  process.stdout.write(body);
}
