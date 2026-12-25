// Keep package.json, src-tauri/tauri.conf.json and the Rust crate version in
// sync with the Git tag that triggered a release build.
import { readFileSync, writeFileSync } from "node:fs";

const raw = process.env.RELEASE_TAG ?? "";
const version = raw.replace(/^v/, "").trim();

if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Invalid release tag: "${raw}" (expected v1.2.3)`);
  process.exit(1);
}

function updateJson(path) {
  const data = JSON.parse(readFileSync(path, "utf8"));
  data.version = version;
  if (path === "package-lock.json" && data.packages?.[""]) {
    data.packages[""].version = version;
  }
  writeFileSync(path, `${JSON.stringify(data, null, 2)}\n`);
}

updateJson("package.json");
updateJson("package-lock.json");
updateJson("src-tauri/tauri.conf.json");

const cargoPath = "src-tauri/Cargo.toml";
const cargo = readFileSync(cargoPath, "utf8").replace(
  /^version = "[^"]*"/m,
  `version = "${version}"`,
);
writeFileSync(cargoPath, cargo);

const lockPath = "src-tauri/Cargo.lock";
let lock = readFileSync(lockPath, "utf8");
for (const name of ["hush", "hush-session-protocol"]) {
  lock = lock.replace(
    new RegExp(
      `(\\[\\[package\\]\\]\\r?\\nname = "${name}"\\r?\\nversion = ")[^"]*(")`,
    ),
    `$1${version}$2`,
  );
}
writeFileSync(lockPath, lock);

// Keep the self-hosted relay in sync with the app release.
for (const relayPath of [
  "hush-sync/Cargo.toml",
  "hush-sync/protocol/Cargo.toml",
]) {
  const relay = readFileSync(relayPath, "utf8").replace(
    /^version = "[^"]*"/m,
    `version = "${version}"`,
  );
  writeFileSync(relayPath, relay);
}

for (const lockPath of ["hush-sync/Cargo.lock"]) {
  let lock = readFileSync(lockPath, "utf8");
  for (const name of ["hush-sync", "hush-session-protocol"]) {
    lock = lock.replace(
      new RegExp(
        `(\\[\\[package\\]\\]\\r?\\nname = "${name}"\\r?\\nversion = ")[^"]*(")`,
      ),
      `$1${version}$2`,
    );
  }
  writeFileSync(lockPath, lock);
}

// Keep the Arch PKGBUILD in sync (and reset pkgrel for a new upstream
// version, as pacman packaging conventions require).
const pkgbuildPath = "packaging/arch/PKGBUILD";
const pkgbuild = readFileSync(pkgbuildPath, "utf8")
  .replace(/^pkgver=.*$/m, `pkgver=${version}`)
  .replace(/^pkgrel=.*$/m, "pkgrel=1");
writeFileSync(pkgbuildPath, pkgbuild);

console.log(`Set app version to ${version}`);
