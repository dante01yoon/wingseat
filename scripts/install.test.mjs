// The installer against a local copy of GitHub's release pages, with an archive from package.sh.
//
//   cargo build --release && node --test scripts/install.test.mjs
//
// install.sh runs unchanged. A `curl` of its own first in PATH sends its github.com addresses here.
// Every home is a temporary folder, so nothing is installed on this Mac.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";

const file = (path) => fileURLToPath(new URL(path, import.meta.url));
const NAME = "wingseat-1.2.3-macos-arm64-unsigned";
const root = mkdtempSync(join(tmpdir(), "wingseat-install-"));
const built = readFileSync(file("../target/release/wingseat"));

/** What the server does differently in this test. */
let server, archive, checksum, change;

/** Packs `binary` like a release. */
function pack(folder, make) {
  const directory = join(root, folder);
  mkdirSync(directory);
  make(join(directory, "wingseat"));
  // An unsigned release, whatever this shell has set.
  const env = { PATH: process.env.PATH, TMPDIR: tmpdir() };
  execFileSync(file("package.sh"), [join(directory, "wingseat"), "1.2.3"], { env, stdio: "pipe" });
  return [readFileSync(join(directory, `${NAME}.tar.gz`)), readFileSync(join(directory, `${NAME}.tar.gz.sha256`))];
}

before(async () => {
  [archive, checksum] = pack("release", (path) => copyFileSync(file("../target/release/wingseat"), path));
  server = createServer(({ url }, reply) => {
    const path = url.replace("/dante01yoon/wingseat/releases", "");
    if (path === "/latest") return reply.writeHead(302, { location: change.latest ?? "/dante01yoon/wingseat/releases/tag/v1.2.3" }).end();
    if (path === "/tag/v1.2.3" || path === "") return reply.end("a page");
    if (path === `/download/v1.2.3/${NAME}.tar.gz.sha256`) return reply.end(change.checksum ?? checksum);
    if (path !== `/download/v1.2.3/${NAME}.tar.gz`) return reply.writeHead(404).end();
    const body = change.archive ?? archive;
    reply.writeHead(200, { "content-length": body.length });
    if (!change.cutAt) return reply.end(body);
    reply.write(body.subarray(0, change.cutAt), () => reply.destroy());
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
});
after(() => {
  server.close();
  rmSync(root, { recursive: true });
});

const program = (directory, name, text) => writeFileSync(join(directory, name), `#!/bin/bash\n${text}\n`, { mode: 0o755 });

/** Everything below a folder, with contents, kinds and modes. */
const contents = (directory) =>
  Object.fromEntries(readdirSync(directory, { recursive: true }).sort().map((name) => {
    const path = join(directory, name);
    const stat = statSync(path);
    return [name, [stat.mode, stat.isDirectory() ? "folder" : readFileSync(path, "base64")]];
  }));

/** Runs the installer as `curl … | sh` does, in a home of its own. */
async function install({ serve = {}, home = () => {}, programs = {}, path = "" } = {}) {
  change = serve;
  const directory = mkdtempSync(join(root, "run-"));
  const [own, temporary, bin] = ["home", "tmp", "bin"].map((name) => join(directory, name));
  for (const folder of [own, temporary, bin]) mkdirSync(folder);
  writeFileSync(join(own, ".zshrc"), "# mine\n");
  home(own);
  const local = `http://127.0.0.1:${server.address().port}`;
  program(bin, "curl", `args=("\${@/#https:\\/\\/github.com/${local}}")\nexec /usr/bin/curl "\${args[@]/#=https/=http}"`);
  for (const [name, text] of Object.entries(programs)) program(bin, name, text);
  const earlier = contents(own);
  const shell = spawn("/bin/sh", [], {
    env: { HOME: own, TMPDIR: temporary, PATH: `${bin}:/usr/bin:/bin:/usr/sbin:/sbin${path && `:${join(own, path)}`}` },
  });
  let said = "";
  for (const stream of [shell.stdout, shell.stderr]) stream.on("data", (chunk) => (said += chunk));
  shell.stdin.end(serve.script ?? readFileSync(file("install.sh")));
  const [code] = await once(shell, "close");
  assert.deepEqual(readdirSync(temporary), [], "nothing is left in the temporary folder");
  return { code, said, home: own, earlier, target: join(own, ".local/bin/wingseat") };
}

/** It failed for this reason, and the home is as it was. */
function changedNothing({ code, said, home, earlier }, why) {
  assert.notEqual(code, 0, said);
  assert.match(said, why);
  assert.match(said, /Nothing was installed or changed/);
  assert.deepEqual(contents(home), earlier);
}

test("installs the program, and says what it is and how to undo it", async () => {
  const { code, said, home, target } = await install();
  assert.equal(code, 0, said);
  assert.ok(readFileSync(target).equals(built));
  assert.match(execFileSync(target, ["--help"], { encoding: "utf8" }), /wingseat host/);
  assert.match(said, /not notarized/);
  assert.match(said, /not in your PATH/);
  const undo = /^To undo: (.*)$/m.exec(said)[1];
  assert.equal(undo, `rm ${target}`);
  assert.equal(readFileSync(join(home, ".zshrc"), "utf8"), "# mine\n");
  assert.deepEqual(Object.keys(contents(home)), [".local", ".local/bin", ".local/bin/wingseat", ".zshrc"]);
});

test("replaces an existing install, but only with a good download", async () => {
  const old = (home) => {
    mkdirSync(join(home, ".local/bin"), { recursive: true });
    program(join(home, ".local/bin"), "wingseat", "echo old");
    writeFileSync(join(home, ".local/bin/other"), "other");
  };
  const { code, said, home, target } = await install({ home: old, path: ".local/bin" });
  assert.equal(code, 0, said);
  assert.ok(readFileSync(target).equals(built));
  assert.match(said, /replaced the one that was there/);
  assert.doesNotMatch(said, /not in your PATH/);
  assert.deepEqual(readdirSync(join(home, ".local/bin")).sort(), ["other", "wingseat"]);

  for (const [serve, why] of [
    [{ checksum: `${"0".repeat(64)}  x\n` }, /does not match its checksum/],
    [{ cutAt: 100_000 }, /download failed/],
  ]) changedNothing(await install({ serve, home: old }), why);
});

test("a wrong or empty checksum", async () => {
  changedNothing(await install({ serve: { checksum: `${"0".repeat(64)}  ${NAME}.tar.gz\n` } }), /does not match its checksum/);
  changedNothing(await install({ serve: { checksum: "" } }), /does not match its checksum/);
});

test("a download that is cut off", async () => {
  changedNothing(await install({ serve: { cutAt: archive.length >> 1 } }), /download failed/);
  // A proxy may end it as if it were whole.
  changedNothing(await install({ serve: { archive: archive.subarray(0, archive.length >> 1) } }), /does not match its checksum/);
});

test("an installer that is cut off does nothing", async () => {
  const script = readFileSync(file("install.sh"), "utf8");
  for (const part of [0.3, 0.6, 0.9]) {
    const { home, earlier } = await install({ serve: { script: script.slice(0, script.length * part) } });
    assert.deepEqual(contents(home), earlier);
  }
  const { home, earlier } = await install({ serve: { script: script.trimEnd().slice(0, -"main".length) } });
  assert.deepEqual(contents(home), earlier);
});

test("an Intel Mac, and a macOS that is too old", async () => {
  changedNothing(await install({ programs: { sysctl: "echo 0" } }), /Apple silicon/);
  changedNothing(await install({ programs: { sysctl: "exit 1" } }), /Apple silicon/);
  changedNothing(await install({ programs: { sw_vers: "echo 13.7.8" } }), /macOS 14 or later, and this is 13.7.8/);
});

test("a program that does not run here", async () => {
  // package.sh packs arm64 only, so this one is arm64 with a signature that macOS rejects.
  const [archive, checksum] = pack("broken", (path) => {
    copyFileSync(file("../target/release/wingseat"), path);
    execFileSync("codesign", ["--remove-signature", path], { stdio: "pipe" });
  });
  changedNothing(await install({ serve: { archive, checksum } }), /does not run on this Mac/);
});

test("no release, no network", async () => {
  changedNothing(await install({ serve: { latest: "/dante01yoon/wingseat/releases" } }), /no release yet/);
  changedNothing(await install({ programs: { curl: "exit 6" } }), /GitHub did not say/);
});

test("a place that cannot be written to", async () => {
  const home = (own) => {
    mkdirSync(join(own, ".local/bin"), { recursive: true });
    chmodSync(join(own, ".local/bin"), 0o500);
  };
  changedNothing(await install({ home }), /cannot be written to/);
  changedNothing(await install({ home: (own) => mkdirSync(join(own, ".local/bin/wingseat"), { recursive: true }) }), /is a directory/);
  changedNothing(await install({ home: (own) => writeFileSync(join(own, ".local"), "a file") }), /cannot be made/);
  // The disk is full, or the move fails: a folder that was not there is not left behind.
  changedNothing(await install({ programs: { mv: "exit 1" } }), /cannot be replaced/);
});
