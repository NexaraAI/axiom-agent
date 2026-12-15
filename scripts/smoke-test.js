const { execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

function findBinary() {
  if (process.env.AXIOM_AGENT_BINARY_PATH) return process.env.AXIOM_AGENT_BINARY_PATH;
  const exe = process.platform === "win32" ? "axiom.exe" : "axiom";
  const candidates = [
    path.join(__dirname, "..", "target", "release", exe),
    path.join(__dirname, "..", "target", "debug", exe),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  throw new Error("axiom binary not found; run cargo build -p axiom-cli first");
}

function run(bin, args, env) {
  return execFileSync(bin, args, {
    encoding: "utf8",
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
}

function check(name, fn) {
  try {
    fn();
    console.log(`ok - ${name}`);
  } catch (err) {
    console.error(`FAIL - ${name}: ${err.message}`);
    if (err.stdout) console.error(err.stdout.toString());
    if (err.stderr) console.error(err.stderr.toString());
    process.exit(1);
  }
}

function assert(cond, message) {
  if (!cond) throw new Error(message);
}

const bin = findBinary();
const base = fs.mkdtempSync(path.join(os.tmpdir(), "axiom-smoke-"));
const home = path.join(base, "home");
const ws = path.join(base, "ws");
fs.mkdirSync(ws, { recursive: true });
fs.writeFileSync(path.join(ws, "README.md"), "# Smoke\nhello from smoke\n");
const env = { AXIOM_HOME: home };

check("onboarding (mock)", () => {
  run(bin, ["onboarding", "--non-interactive", "--provider", "mock", "--workspace", ws], env);
});

check("echo run", () => {
  const out = run(bin, ["--provider", "mock", "run", "echo:smoke-pass", "--workspace", ws], env);
  assert(out.includes("smoke-pass"), `expected echo output, got: ${out}`);
});

check("tool demo run", () => {
  const out = run(bin, ["--provider", "mock", "run", "please run the tool demo", "--yes", "--workspace", ws], env);
  assert(out.includes("Tool result received"), `expected tool summary, got: ${out}`);
  assert(out.includes("hello from smoke"), `expected README content, got: ${out}`);
});

check("json run", () => {
  const out = run(bin, ["--provider", "mock", "run", "echo:json-one", "--json", "--no-proof", "--workspace", ws], env);
  const v = JSON.parse(out.trim());
  assert(v.response === "json-one", `unexpected response: ${out}`);
});

check("sessions list + doctor", () => {
  const sessions = run(bin, ["sessions", "list"], env);
  assert(sessions.includes("session-"), `expected sessions, got: ${sessions}`);
  const doctor = JSON.parse(run(bin, ["doctor", "--json"], env));
  const expectedVersion = require("../package.json").version;
  assert(doctor.version === expectedVersion, `unexpected doctor: ${JSON.stringify(doctor)}`);
});

console.log("smoke test passed");
