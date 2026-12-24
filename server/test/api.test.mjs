// Runs the worker on this computer, with an empty database.
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";

const port = 8797, at = `http://127.0.0.1:${port}`;
let dir, dev;
const p = (c) => c.repeat(64), box = (c) => c.repeat(80);
const post = async (call, body, ip = "1.1.1.1") => {
  const r = await fetch(`${at}/v1/${call}`, { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body), headers: { "cf-connecting-ip": ip } });
  return [r.status, await r.json()];
};

before(async () => {
  dir = mkdtempSync(".wrangler-test-");
  const env = { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" };
  execFileSync("npx", ["wrangler", "d1", "migrations", "apply", "teleshelf-accounts", "--local", "--persist-to", dir], { env, stdio: "pipe" });
  dev = spawn("npx", ["wrangler", "dev", "--local", "--port", port, "--persist-to", dir], { env, stdio: "pipe", detached: true });
  for (let i = 0; ; i++) {
    try { if ((await fetch(at)).ok) break; } catch {}
    if (i > 100) throw new Error("the worker doesn't start");
    await new Promise((r) => setTimeout(r, 200));
  }
});
after(() => { try { process.kill(-dev.pid); } catch {} rmSync(dir, { recursive: true, force: true }); });

const ann = { name: "ann", auth: p("a"), recovery: p("b"), box: box("A"), rbox: box("B") };

test("sign up, log in, change, delete", async () => {
  assert.deepEqual(await post("signup", ann), [201, { ok: true }]);
  assert.equal((await post("signup", { ...ann, auth: p("c") }))[0], 409);
  assert.deepEqual(await post("login", { name: "ann", auth: p("a") }), [200, { box: box("A") }]);
  assert.deepEqual(await post("login", { name: "ann", recovery: p("b") }), [200, { box: box("B") }]);
  assert.deepEqual(await post("login", { name: "ann", auth: p("b") }), [403, { error: "wrong" }], "one proof isn't the other");
  assert.deepEqual(await post("login", { name: "nobody", auth: p("a") }), [403, { error: "wrong" }]);
  assert.equal((await post("save", { name: "ann", auth: p("a"), box: box("C"), rbox: box("D") }))[0], 200);
  assert.equal((await post("login", { name: "ann", auth: p("a") }))[1].box, box("C"));
  assert.equal((await post("save", { name: "ann", recovery: p("b"), box: box("E"), rbox: box("F") }))[0], 400, "needs a new password");
  assert.equal((await post("save", { name: "ann", recovery: p("b"), box: box("E"), rbox: box("F"), new_auth: p("d") }))[0], 200);
  assert.equal((await post("login", { name: "ann", auth: p("a") }))[0], 403, "the old password is out");
  assert.equal((await post("login", { name: "ann", auth: p("d") }))[1].box, box("E"));
  assert.equal((await post("delete", { name: "ann", auth: p("a") }))[0], 403);
  assert.equal((await post("delete", { name: "ann", auth: p("d") }))[0], 200);
  assert.equal((await post("login", { name: "ann", auth: p("d") }))[0], 403);
});

test("nonsense is refused", async () => {
  for (const b of ["", "[]", "null", "{", JSON.stringify({ ...ann, name: "A B" }), JSON.stringify({ ...ann, name: ["ann"] , auth: 1 }), JSON.stringify({ ...ann, box: "<" }), JSON.stringify({ ...ann, name: "x' OR 1=1 --" })]) assert.equal((await post("signup", b))[0], 400, b);
  assert.equal((await post("signup", { ...ann, box: "A".repeat(30_000) }))[0], 413);
  assert.equal((await post("toString", ann))[0], 404);
  assert.equal((await fetch(`${at}/v1/login`)).status, 405);
});

test("guessing is slowed down, for the guesser only", async () => {
  assert.equal((await post("signup", { ...ann, name: "bob" }, "2.2.2.2"))[0], 201);
  // All at once, too.
  const r = await Promise.all([...Array(14)].map(() => post("login", { name: "bob", auth: p("0") }, "6.6.6.6")));
  assert.equal(r.filter((x) => x[0] === 403).length, 10);
  const [s, b] = await post("login", { name: "bob", auth: p("a") }, "6.6.6.6");
  assert.ok(s === 429 && b.seconds > 800 && b.seconds <= 900, "even with the right one");
  assert.equal((await post("login", { name: "bob", auth: p("a") }, "7.7.7.7"))[0], 200);
  for (let i = 0; i < 30; i++) assert.equal((await post("login", { name: "bob", auth: p("a") }, "7.7.7.7"))[0], 200, "right ones don't add up");
});

test("only a few accounts from one place", async () => {
  const r = [];
  for (let i = 0; i < 7; i++) r.push((await post("signup", { ...ann, name: `many${i}` }, `2001:db8:1:2::${i}`))[0]);
  assert.deepEqual(r, [201, 201, 201, 201, 201, 429, 429]);
});
