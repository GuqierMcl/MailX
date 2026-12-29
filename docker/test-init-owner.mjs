// Run against the built image. Use a disposable volume and loopback-only port.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";

const image = process.argv[2];
assert(image, "usage: node docker/test-init-owner.mjs <image>");
const password = "test pass " + randomUUID();
const email = "owner@example.test";
const server = "mailx-init-" + randomUUID();

function docker(args, expected = 0, input) {
  const result = spawnSync("docker", args, { input, encoding: "utf8", timeout: 30_000 });
  if (result.error) throw result.error;
  assert(!result.stdout.includes(password) && !result.stderr.includes(password), "password leaked");
  assert(!result.stdout.includes("Initial Password"), "unexpected generated password");
  assert.equal(result.status, expected, args.join(" ") + "\n" + result.stderr);
  return result.stdout.trim();
}

const volume = docker(["volume", "create"]);
const mount = ["-v", volume + ":/data"];
const options = [...mount, "-e", "PUID=12001", "-e", "PGID=12002",
  "-e", "MAILX_DATA_DIR=/data/ignored", "-e", "MAILX_DATA_DIR_FILE=/data/location",
  "-e", "MAILX_MASTER_KEY_FILE=/data/key"];
const init = ["init-owner", "--email", email, "--password-file", "/data/password"];
const restricted = ["--ipc=none", "--read-only", "--cap-drop=CHOWN"];

function inspectVolume(script, input) {
  return docker(["run", "--rm", "-i", ...mount, "--entrypoint", "sh", image, "-euc", script], 0, input);
}

function run(command, expected, extra = [], input) {
  return docker(["run", "--rm", "-i", ...options, ...extra, image, ...command], expected, input);
}

function checkStoragePermissions() {
  // The top-level mount stays writable. Check access after dropping privileges.
  const inspect = (script) => inspectVolume(`
    cd '/data/test volume'
    set -- mail/mailx-*.sqlite3
    test "$#" = 1
    test -f "$1"
    database=$1
    ${script}
  `);
  const snapshot = () => inspect('sha256sum auth/instance.sqlite3 "$database"');
  const before = snapshot();
  for (const path of ["auth", "mail", "auth/instance.sqlite3", "$database"]) {
    inspect(`chmod u-w "${path}"`);
    run(init, 1, restricted);
    inspect(`chmod u+w "${path}"`);
  }
  for (const suffix of ["-wal", "-shm", "-journal"]) {
    inspect(`
      test ! -e "$database${suffix}"
      touch "$database${suffix}"
      chmod 000 "$database${suffix}"
    `);
    run(init, 1, restricted);
    inspect(`
      test -f "$database${suffix}"
      test ! -s "$database${suffix}"
      rm "$database${suffix}"
    `);
  }
  assert.equal(snapshot(), before);
}

async function checkLogin() {
  const origin = "http://" + docker(["port", server, "8080/tcp"]);
  for (let attempt = 0; attempt < 80; ++attempt) {
    const response = await fetch(origin + "/api/v1/readyz", { signal: AbortSignal.timeout(1500) }).catch(() => null);
    if (response?.ok) break;
    if (attempt === 79) assert.fail("Server did not become ready");
    await delay(200);
  }
  const session = await fetch(origin + "/api/v1/auth/session");
  assert.equal((await session.json()).data.setupRequired, false);
  const login = await fetch(origin + "/api/v1/auth/local/login", {
    method: "POST", headers: { Origin: origin, "Content-Type": "application/json" },
    body: JSON.stringify({ email, password }),
  });
  assert.equal(login.status, 200);
  const { data } = await login.json();
  assert.equal(data.authenticated, true);
  assert.equal(data.owner.email, email);
  assert.equal(data.owner.totpEnabled, false);
  assert(data.instanceId);
  return data.instanceId;
}

try {
  inspectVolume(`
    mkdir '/data/test volume'
    echo /data/unexpected > '/data/location '
    printf '  /data/test volume  \\r\\nignored' > /data/location
    printf '%064d\\n' 1 > /data/key
    printf 'short\\n' > /data/short
    cat > /data/password
    chmod 644 /data/location /data/key /data/short /data/password
    ln -s '/data/test volume' /data/link
  `, "\ufeff" + password + "\u0085\nignored\n");
  run(["serve", "--data-dir", "/data/unexpected"], 2);
  run([...init, "--email", email], 2);
  run(["init-owner", "--email", "invalid"], 1);
  run(["init-owner", "--email", email, "--password-file", "/data/short"], 1);
  run([...init, "--public-origin", "https://example.test:0"], 1);
  run([...init, "--trusted-proxy", "invalid"], 1);
  run([...init, "--data-dir", "/data/missing/../unexpected"], 1);
  run([...init, "--data-dir", "/data/link/subdir"], 1);
  run([...init, "--data-dir", "/data/unexpected", "--trusted-proxy", "invalid"], 1);
  run(init, 1, ["--cap-drop=CHOWN"]); // This empty mount still needs its owner changed.
  inspectVolume(`
    test "$(stat -c '%u:%g' '/data/test volume')" = '0:0'
    test -z "$(ls -A '/data/test volume')"
    test ! -e /data/missing && test ! -e /data/unexpected && test ! -e /data/ignored
  `);

  // An inherited pipe can only be consumed once. A second read would see EOF.
  run(["init-owner", "--email", email, "--password-file", "/dev/stdin"], 0, ["--ipc=none"], password + "\n");
  inspectVolume(`
    cd '/data/test volume'
    test "$(stat -c '%u:%g' .)" = '12001:12002'
    test -f auth/instance.sqlite3 && test ! -e auth/master.key && test ! -e /data/ignored
  `);
  run(init, 3, ["--user", "12001:12002"]);
  run(init, 3, ["--cap-drop=CHOWN"]);
  run(init, 1, ["-e", "MAILX_DATA_DIR_FILE=/data/location "]);
  inspectVolume("test ! -e /data/unexpected");
  run(["init-owner", "--email", "other@example.test"], 1);
  run(init, 1, ["-e", "PUID=12003", "-e", "PGID=12004"]);
  run([...init, "--data-dir", "/data/test volume"], 3, ["-e", "MAILX_DATA_DIR_FILE=/data/missing"]);
  const serve = ["run", "-d", "--name", server, "-p", "127.0.0.1::8080", ...options];
  docker([...serve, image]);
  const instance = await checkLogin();
  run(init, 1); // A live server owns the exclusive lock.
  docker(["stop", server]);
  assert.equal(docker(["inspect", "--format", "{{.State.ExitCode}}", server]), "0");
  docker(["rm", "-v", server]);
  checkStoragePermissions();
  run(init, 3, restricted);
  docker([...serve, ...restricted, image]);
  assert.equal(await checkLogin(), instance);
  docker(["stop", server]);
  assert.equal(docker(["inspect", "--format", "{{.State.ExitCode}}", server]), "0");
  docker(["start", server]);
  assert.equal(await checkLogin(), instance);
  console.log("Owner provisioning, volume ownership, exit codes and restart login passed.");
} finally {
  spawnSync("docker", ["rm", "-fv", server]);
  docker(["volume", "rm", volume]);
}
