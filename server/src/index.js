// Teleshelf accounts. Keeps one locked box per account and hands it to whoever
// proves the password or the recovery key. It never sees either of them, nor
// what's in the box: see README.md.

const NAME = /^[a-z0-9][a-z0-9_.-]{2,31}$/;
const PROOF = /^[0-9a-f]{64}$/;
const BOX = /^[A-Za-z0-9+/=]{40,8192}$/;
const HOUR = 3600_000;
const WRONG = { most: 10, span: HOUR / 4 };
// Against one name from everywhere at once. High, so that nobody is easily
// locked out by others.
const WRONG_ALL = { most: 200, span: HOUR };
const NEW = { most: 5, span: 24 * HOUR };

const answer = (status, body) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
const no = (status, error, more) => answer(status, { error, ...more });

async function hash(s) {
  const b = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, "0")).join("");
}

function same(a, b) {
  let d = a.length ^ b.length;
  for (let i = 0; i < a.length; i++) d |= a.charCodeAt(i) ^ b.charCodeAt(i % b.length);
  return d === 0;
}

// Counts one more for `who`; the time until which it's too many, or 0.
async function count(db, who, limit, now) {
  const r = await db
    .prepare("INSERT INTO tries VALUES(?1, 1, ?2) ON CONFLICT(who) DO UPDATE SET n = CASE WHEN until <= ?3 THEN 1 ELSE n + 1 END, until = CASE WHEN until <= ?3 THEN ?2 ELSE until END RETURNING n, until")
    .bind(who, now + limit.span, now)
    .first();
  return r.n > limit.most ? r.until : 0;
}

const wait = (until, now) => no(429, "wait", { seconds: Math.ceil((until - now) / 1000) });

// The account, if the proof is right. Tries are counted before looking, so
// that many at once don't slip through; a right one clears them.
async function enter(db, ip, b, now) {
  const by = PROOF.test(b.auth) ? "auth" : PROOF.test(b.recovery) ? "recovery" : null;
  if (!NAME.test(b.name) || !by) return { bad: no(400, "form") };
  const [mine, all] = [`in ${b.name} ${ip}`, `in ${b.name}`];
  const until = (await count(db, mine, WRONG, now)) || (await count(db, all, WRONG_ALL, now));
  if (until) return { bad: wait(until, now) };
  const a = await db.prepare("SELECT * FROM accounts WHERE name = ?").bind(b.name).first();
  const ok = same(await hash(b[by]), a ? a[by] : "0".repeat(64));
  if (!a || !ok) return { bad: no(403, "wrong") };
  await db.batch([db.prepare("DELETE FROM tries WHERE who = ?").bind(mine), db.prepare("UPDATE tries SET n = n - 1 WHERE who = ?").bind(all)]);
  return { a, by };
}

const calls = {
  async signup(db, ip, b, now) {
    if (!NAME.test(b.name) || !PROOF.test(b.auth) || !PROOF.test(b.recovery) || !BOX.test(b.box) || !BOX.test(b.rbox)) return no(400, "form");
    if (await db.prepare("SELECT 1 FROM accounts WHERE name = ?").bind(b.name).first()) return no(409, "taken");
    const until = await count(db, `new ${ip}`, NEW, now);
    if (until) return wait(until, now);
    const r = await db
      .prepare("INSERT INTO accounts VALUES(?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING")
      .bind(b.name, await hash(b.auth), await hash(b.recovery), b.box, b.rbox, now, now)
      .run();
    return r.meta.changes ? answer(201, { ok: true }) : no(409, "taken");
  },

  // With the password: the box it opens. With the recovery key: the other.
  async login(db, ip, b, now) {
    const { a, by, bad } = await enter(db, ip, b, now);
    return bad ?? answer(200, { box: by === "auth" ? a.box : a.rbox });
  },

  // New contents, and a new password if there's one.
  async save(db, ip, b, now) {
    if (!BOX.test(b.box) || !BOX.test(b.rbox) || (b.new_auth !== undefined && !PROOF.test(b.new_auth))) return no(400, "form");
    const { a, by, bad } = await enter(db, ip, b, now);
    if (bad) return bad;
    // A box locked with a password nobody can log in with would be lost.
    if (by === "recovery" && !b.new_auth) return no(400, "form");
    const auth = b.new_auth ? await hash(b.new_auth) : a.auth;
    // Unless the password was changed meanwhile.
    const r = await db.prepare("UPDATE accounts SET auth = ?, box = ?, rbox = ?, changed = ? WHERE name = ? AND auth = ?").bind(auth, b.box, b.rbox, now, b.name, a.auth).run();
    return r.meta.changes ? answer(200, { ok: true }) : no(403, "wrong");
  },

  async delete(db, ip, b, now) {
    const { bad } = await enter(db, ip, b, now);
    if (bad) return bad;
    await db.prepare("DELETE FROM accounts WHERE name = ?").bind(b.name).run();
    return answer(200, { ok: true });
  },
};

export default {
  async fetch(req, env) {
    const path = new URL(req.url).pathname;
    if (req.method === "GET" && path === "/") return new Response("Teleshelf accounts\n");
    const call = path.startsWith("/v1/") && Object.hasOwn(calls, path.slice(4)) ? calls[path.slice(4)] : null;
    if (!call) return no(404, "unknown");
    if (req.method !== "POST") return no(405, "post");
    if (Number(req.headers.get("content-length") ?? 1e9) > 20_000) return no(413, "large");
    let b;
    try {
      b = JSON.parse(await req.text());
    } catch {}
    if (!b || typeof b !== "object") return no(400, "form");
    const now = Date.now();
    try {
      // Senders are only kept as a hash, and not for long. One person has a
      // whole /64 of IPv6.
      const from = req.headers.get("cf-connecting-ip") ?? "local";
      const ip = (await hash(`teleshelf ${from.includes(":") ? from.split(":").slice(0, 4).join(":") : from}`)).slice(0, 24);
      if (Math.random() < 0.05) await env.DB.prepare("DELETE FROM tries WHERE until <= ?").bind(now).run();
      return await call(env.DB, ip, b, now);
    } catch (e) {
      console.error(e);
      return no(500, "server");
    }
  },
};
