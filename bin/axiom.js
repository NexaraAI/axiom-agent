#!/usr/bin/env node
const { spawnSync } = require("child_process");
const crypto = require("crypto");
const fs = require("fs");
const https = require("https");
const os = require("os");
const path = require("path");

const VERSION = require("../package.json").version;
const REPO = "NexaraAI/axiom-agent";

function platformLabel() {
  if (process.platform === "win32") return "windows";
  if (process.platform === "darwin") return "mac";
  return "linux";
}

function archLabel() {
  return process.arch === "arm64" ? "arm64" : "x86_64";
}

function assetName() {
  const ext = process.platform === "win32" ? ".exe" : "";
  return `axiom-${platformLabel()}-${archLabel()}${ext}`;
}

function cachePath() {
  const dir = path.join(os.homedir(), ".axiom-agent", "bin");
  return { dir, file: path.join(dir, `axiom-${VERSION}-${assetName()}`) };
}

function download(url) {
  return new Promise((resolve, reject) => {
    https
      .get(url, (res) => {
        if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
          resolve(download(res.headers.location));
          return;
        }
        if (res.statusCode !== 200) {
          reject(new Error(`download failed (${res.statusCode}) for ${url}`));
          return;
        }
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("end", () => resolve(Buffer.concat(chunks)));
      })
      .on("error", reject);
  });
}

async function ensureBinary() {
  if (process.env.AXIOM_AGENT_BINARY_PATH) {
    return process.env.AXIOM_AGENT_BINARY_PATH;
  }
  const { dir, file } = cachePath();
  if (fs.existsSync(file)) return file;
  fs.mkdirSync(dir, { recursive: true });
  const asset = assetName();
  const base = `https://github.com/${REPO}/releases/download/v${VERSION}`;
  const bytes = await download(`${base}/${asset}`);
  try {
    const sums = (await download(`${base}/SHA256SUMS`)).toString("utf8");
    const line = sums.split("\n").find((l) => l.includes(asset));
    if (line) {
      const expected = line.split(/\s+/)[0].trim().toLowerCase();
      const actual = crypto.createHash("sha256").update(bytes).digest("hex");
      if (actual !== expected) {
        throw new Error(`checksum mismatch for ${asset}`);
      }
    }
  } catch (err) {
    if (err.message.includes("checksum mismatch")) throw err;
  }
  fs.writeFileSync(file, bytes);
  if (process.platform !== "win32") fs.chmodSync(file, 0o755);
  return file;
}

async function main() {
  let bin;
  try {
    bin = await ensureBinary();
  } catch (err) {
    console.error(`axiom: failed to obtain binary: ${err.message}`);
    console.error(`Download axiom ${assetName()} from https://github.com/${REPO}/releases and set AXIOM_AGENT_BINARY_PATH.`);
    process.exit(1);
  }
  const result = spawnSync(bin, process.argv.slice(2), { stdio: "inherit" });
  if (result.error) {
    console.error(`axiom: ${result.error.message}`);
    process.exit(1);
  }
  process.exit(result.status === null ? 1 : result.status);
}

main();
