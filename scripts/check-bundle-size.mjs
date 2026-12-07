import { readdir, stat } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const assetsDir = fileURLToPath(new URL("../dist/assets/", import.meta.url));
const maxBytes = 480 * 1024;
const assets = (await readdir(assetsDir)).filter((file) => /^index-.*\.js$/.test(file));

if (assets.length !== 1) {
  throw new Error(`Expected one initial JavaScript bundle, found ${assets.length}`);
}

const file = join(assetsDir, assets[0]);
const { size } = await stat(file);
console.log(`Initial JavaScript bundle: ${(size / 1024).toFixed(1)} KiB / 480 KiB`);

if (size > maxBytes) {
  console.error(`Bundle budget exceeded by ${size - maxBytes} bytes: ${assets[0]}`);
  process.exitCode = 1;
}
