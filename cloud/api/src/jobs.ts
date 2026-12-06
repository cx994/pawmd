// The account's long work (docs/design/cloud-sync.md §5.2–5.5), run by the
// Account Durable Object's alarm one step at a time. The service runs on the
// free Workers plan, so no Queues, and each step stays small: a few dozen
// calls to R2, D1 or other objects (50 subrequests per invocation), a few
// MB of data and a few thousand rows. A step returns its next state; the
// alarm saves it and runs the next step right away, or at `due`.
//
// - gc: daily. Thins each library's log (Library.thin), marks every object
//   reachable from what is left (heads first, so usage splits into current
//   and history), then removes what wasn't reached and is older than GRACE.
// - export: plans the files (a library's head tree, plus every version when
//   history is asked for), then writes the zip to R2 as a multipart upload in
//   equal 5 MiB parts; what doesn't fill a part waits in `ex_carry`.
// - drop: a library deleted more than 30 days ago: its Durable Object, its
//   history index and its row; its objects go with the next collection.
// - purge: the account was deleted: libraries, R2 objects, D1 rows, and last
//   this object's own storage.

import * as zlib from "node:zlib";
import { P } from "../../shared/api";
import { BadObject, decodeChunks, decodeCommit, decodeTree, stored } from "../../shared/objects";
import type { Account } from "./account";
import { centralHeader, component, dataDescriptor, end, localHeader, versionName, wallClock } from "./zip";

export type JobName = "purge" | "drop" | "export" | "gc";
/** The next state (and when to run it; now if absent), null when the job is done, "gone" when the account is. */
export type Step = { state: any; due?: number } | null | "gone";
type Job = (a: Account, user: string, s: any) => Promise<Step>;

const DAY = 86_400_000;
const GRACE = 7 * DAY;
/** Every part of a multipart upload but the last must be the same size in R2. */
export const PART = 5 * 1024 * 1024;

export const blobKey = (user: string, sha: string) => `u/${user}/o/${sha}`;

export function jobTables(sql: SqlStorage) {
  sql.exec(`
    CREATE TABLE IF NOT EXISTS gc_todo (sha TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS gc_roots (sha TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS ex_todo (id INTEGER PRIMARY KEY, a TEXT, b TEXT NOT NULL, prefix TEXT NOT NULL, hist INTEGER NOT NULL, time INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS ex_files (n INTEGER PRIMARY KEY, path TEXT NOT NULL, sha TEXT NOT NULL, size INTEGER NOT NULL, chunks TEXT,
      time INTEGER NOT NULL, crc INTEGER NOT NULL DEFAULT 0, off INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS ex_carry (i INTEGER PRIMARY KEY, bytes BLOB NOT NULL);`);
}

const inList = (n: number) => Array(n).fill("?").join(",");

// ---- Garbage collection and thinning (§5.2, §5.4) ----

async function gc(a: Account, user: string, s: any): Promise<Step> {
  const env = a.x, t = Date.now();
  switch (s.phase) {
    case "start": {
      // Nothing written since the last full run: only thinning and aging need a pass, weekly.
      if (!a.get("dirty") && t - (a.get("gc_full") ?? 0) < GRACE) return finishGc(a, user, null);
      a.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
      // Deleted libraries too: they can be brought back for 30 days.
      const libs = (await env.DB.prepare("SELECT id FROM libraries WHERE user_id = ? ORDER BY id").bind(user).all<{ id: string }>()).results.map((r) => r.id);
      a.set("dirty", 0);
      return { state: { phase: "thin", epoch: (a.get("gc_epoch") ?? 0) + 1, started: t, libs, i: 0 } };
    }
    case "thin": {
      const part: string[] = s.libs.slice(s.i, s.i + 6);
      const stmts: D1PreparedStatement[] = [];
      for (const id of part) {
        const r = await env.LIBRARY.get(env.LIBRARY.idFromName(id)).thin(user, s.started);
        if (r.head) a.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) VALUES (?)", r.head);
        for (const c of r.retained) a.sql.exec("INSERT OR IGNORE INTO gc_roots (sha) VALUES (?)", c);
        for (let i = 0; i < r.removed.length; i += 90) {
          const seqs = r.removed.slice(i, i + 90);
          stmts.push(env.DB.prepare(`DELETE FROM file_versions WHERE library_id = ? AND seq IN (${inList(seqs.length)})`).bind(id, ...seqs));
        }
      }
      for (let i = 0; i < stmts.length; i += 50) await env.DB.batch(stmts.slice(i, i + 50));
      const i = s.i + part.length;
      return { state: i >= s.libs.length ? { ...s, i, phase: "mark", cur: 1 } : { ...s, i } };
    }
    case "mark": {
      let budget = 1200, empty = false;
      while (budget > 0 && !empty) {
        const rows = a.sql.exec("SELECT sha FROM gc_todo LIMIT 100").toArray();
        if (!rows.length) empty = true;
        for (const r of rows) { a.sql.exec("DELETE FROM gc_todo WHERE sha = ?", r.sha); budget -= mark(a, r.sha as string, s.epoch, s.cur); }
      }
      if (!empty) return { state: s };
      if (s.cur === 1) {
        // The heads are done: now the history only older commits reach.
        a.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) SELECT sha FROM gc_roots; DELETE FROM gc_roots;");
        return { state: { ...s, cur: 0 } };
      }
      a.set("history", a.sql.exec("SELECT COALESCE(SUM(size), 0) AS n FROM objects WHERE epoch = ? AND cur = 0", s.epoch).one().n);
      return { state: { ...s, phase: "sweep" } };
    }
    case "sweep": {
      const cutoff = s.started - GRACE;
      for (let k = 0; k < 5; k++) {
        // Nothing else runs on this object meanwhile, so an upload can't revive an object being removed.
        const n = await a.exclusive(async () => {
          const rows = a.sql.exec("SELECT sha, kind FROM objects WHERE created < ? AND (epoch IS NULL OR epoch != ?) LIMIT 1000", cutoff, s.epoch).toArray();
          const keys = rows.filter((r) => r.kind === "blob").map((r) => blobKey(user, r.sha as string));
          if (keys.length) { try { await env.OBJECTS.delete(keys); } catch (e) { console.error(e); return -1; } }
          for (let i = 0; i < rows.length; i += 90) {
            const part = rows.slice(i, i + 90).map((r) => r.sha as string);
            a.sql.exec(`DELETE FROM objects WHERE sha IN (${inList(part.length)})`, ...part);
          }
          return rows.length;
        });
        if (n < 0) throw new Error("couldn't delete from R2");
        if (n < 1000) return finishGc(a, user, s);
      }
      return { state: s };
    }
  }
  return finishGc(a, user, null);
}

/** Marks one object and queues what it points at; returns the work it took. */
function mark(a: Account, sha: string, epoch: number, cur: number): number {
  const r = a.sql.exec("SELECT kind, bytes, epoch FROM objects WHERE sha = ? AND state = 1", sha).toArray()[0];
  if (!r || r.epoch === epoch) return 1;
  a.sql.exec("UPDATE objects SET epoch = ?, cur = ? WHERE sha = ?", epoch, cur, sha);
  const leaf = (s: string) => a.sql.exec("UPDATE objects SET epoch = ?, cur = ? WHERE sha = ? AND (epoch IS NULL OR epoch != ?)", epoch, cur, s, epoch);
  const push = (s: string) => a.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) VALUES (?)", s);
  const b = r.bytes ? new Uint8Array(r.bytes as ArrayBuffer) : null;
  try {
    if (r.kind === "commit" && b) { push(decodeCommit(b).tree); return 2; }
    if (r.kind === "tree" && b) {
      const items = decodeTree(b);
      for (const it of items) {
        const [s, k] = stored(it);
        if (k === "blob") leaf(s); else push(s);
        if (it.chunks) leaf(it.sha);
      }
      return 1 + items.length;
    }
    if (r.kind === "chunks" && b) { const c = decodeChunks(b); for (const x of c.chunks) leaf(x); return 1 + c.chunks.length; }
  } catch (e) { if (!(e instanceof BadObject)) throw e; }
  return 1;
}

async function finishGc(a: Account, user: string, s: any): Promise<Step> {
  const t = Date.now();
  if (s) {
    a.set("gc_epoch", s.epoch);
    a.set("gc_full", t);
    a.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
  }
  await a.x.DB.prepare("UPDATE users SET gc_at = ? WHERE id = ?").bind(t, user).run();
  return { state: { phase: "start" }, due: t + DAY };
}

// ---- Export (§5.5) ----

class ExportFailed extends Error {}

/** Bytes waiting for a part to fill up, kept between steps. */
class Carry {
  private parts: Uint8Array[] = [];
  length = 0;
  constructor(private a: Account) {
    for (const r of a.sql.exec("SELECT bytes FROM ex_carry ORDER BY i")) this.add(new Uint8Array(r.bytes as ArrayBuffer));
  }
  add(b: Uint8Array) { if (b.length) { this.parts.push(b); this.length += b.length; } }
  take(n: number): Uint8Array {
    const out = new Uint8Array(n);
    let at = 0;
    while (at < n) {
      const p = this.parts[0], k = Math.min(p.length, n - at);
      out.set(p.subarray(0, k), at);
      at += k;
      if (k === p.length) this.parts.shift(); else this.parts[0] = p.subarray(k);
    }
    this.length -= n;
    return out;
  }
  save() {
    const all = this.take(this.length);
    this.add(all);
    this.a.sql.exec("DELETE FROM ex_carry");
    for (let i = 0; i * 1048576 < all.length; i++) this.a.sql.exec("INSERT INTO ex_carry (i, bytes) VALUES (?, ?)", i, all.slice(i * 1048576, (i + 1) * 1048576).buffer);
  }
}

function commitOf(a: Account, sha: string) {
  const b = a.small(sha, "commit");
  if (!b) throw new ExportFailed(`commit ${sha} isn't stored`);
  return decodeCommit(b);
}

function clearExport(a: Account) { a.sql.exec("DELETE FROM ex_todo; DELETE FROM ex_files; DELETE FROM ex_carry;"); }

async function exportJob(a: Account, user: string, s: any): Promise<Step> {
  try { return await exportStep(a, user, s); }
  catch (e) {
    if (!(e instanceof ExportFailed) || s.phase === "fail") throw e;
    console.error("export failed", e.message);
    return exportStep(a, user, { ...s, phase: "fail" });
  }
}

async function exportStep(a: Account, user: string, s: any): Promise<Step> {
  const env = a.x;
  const todo = (prev: string | null, tree: string, prefix: string, hist: number, time: number) =>
    a.sql.exec("INSERT INTO ex_todo (a, b, prefix, hist, time) VALUES (?, ?, ?, ?, ?)", prev, tree, prefix, hist, time);
  switch (s.phase) {
    case "start": {
      clearExport(a);
      const rows = (await env.DB.prepare("SELECT id, name FROM libraries WHERE user_id = ? AND deleted_at IS NULL ORDER BY created_at, id").bind(user).all<any>()).results;
      // Two libraries may share a name; inside the zip they can't.
      const used = new Set<string>();
      const libs = rows.map((r) => {
        const base = component(r.name);
        let name = base;
        for (let k = 2; used.has(name.toLowerCase()) || used.has(`${name} (history)`.toLowerCase()); k++) name = `${base} (${k})`;
        used.add(name.toLowerCase()); used.add(`${name} (history)`.toLowerCase());
        return { id: r.id as string, name };
      });
      return { state: { ...s, phase: "libs", libs, li: 0 } };
    }
    case "libs": {
      const part: { id: string; name: string }[] = s.libs.slice(s.li, s.li + 10);
      for (const l of part) {
        const lib = env.LIBRARY.get(env.LIBRARY.idFromName(l.id));
        const commits = s.history ? await lib.commits(user) : [];
        const head = s.history ? commits[commits.length - 1]?.commit ?? null : (await lib.head()).commit;
        if (head) { const c = commitOf(a, head); todo(null, c.tree, l.name, 0, c.time); }
        let prev: string | null = null;
        for (const x of commits) {
          const c = commitOf(a, x.commit);
          if (c.tree !== prev) todo(prev, c.tree, `${l.name} (history)`, 1, c.time);
          prev = c.tree;
        }
      }
      const li = s.li + part.length;
      return { state: { ...s, li, phase: li >= s.libs.length ? "plan" : "libs" } };
    }
    case "plan": {
      // Each item: the files of tree b that tree a didn't have (a is null for a head: all of them).
      let budget = 800, empty = false;
      while (budget > 0) {
        const r = a.sql.exec("SELECT id, a, b, prefix, hist, time FROM ex_todo ORDER BY id LIMIT 1").toArray()[0];
        if (!r) { empty = true; break; }
        a.sql.exec("DELETE FROM ex_todo WHERE id = ?", r.id);
        let items, old;
        try { old = new Map((r.a ? a.tree(r.a as string) : []).map((i) => [i.name, i])); items = a.tree(r.b as string); }
        catch (e) { throw new ExportFailed(`tree: ${(e as Error).message}`); }
        for (const it of items) {
          const o = old.get(it.name);
          if (o && o.kind === it.kind && o.sha === it.sha && o.chunks === it.chunks) continue;
          const path = `${r.prefix}/${it.name}`;
          if (it.kind === "dir") todo(o?.kind === "dir" ? o.sha : null, it.sha, path, r.hist as number, r.time as number);
          else a.sql.exec("INSERT INTO ex_files (path, sha, size, chunks, time) VALUES (?, ?, ?, ?, ?)",
            r.hist ? versionName(path, wallClock(r.time as number, s.tz ?? null)) : path, it.sha, it.size ?? 0, it.chunks ?? null, r.time);
        }
        budget -= 1 + items.length;
      }
      if (!empty) return { state: s };
      const up = await env.OBJECTS.createMultipartUpload(s.key, { httpMetadata: { contentType: "application/zip" } });
      const first = (a.sql.exec("SELECT MIN(n) AS n FROM ex_files").one().n as number | null) ?? 0;
      return { state: { ...s, phase: "write", uploadId: up.uploadId, parts: [], pos: 0, n: first, off: -1, crc: 0 } };
    }
    case "write":
    case "cd": {
      const up = env.OBJECTS.resumeMultipartUpload(s.key, s.uploadId);
      const out = new Carry(a), st = { ...s, parts: [...s.parts] };
      const push = (b: Uint8Array) => { out.add(b); st.pos += b.length; };
      const flush = async (last: boolean) => {
        while (out.length >= PART) { const p = await up.uploadPart(st.parts.length + 1, out.take(PART)); st.parts.push({ partNumber: p.partNumber, etag: p.etag }); }
        if (last && (out.length > 0 || st.parts.length === 0)) { const p = await up.uploadPart(st.parts.length + 1, out.take(out.length)); st.parts.push({ partNumber: p.partNumber, etag: p.etag }); }
      };
      if (st.phase === "write") {
        let reads = 0, bytes = 0;
        while (reads < 20 && bytes < PART) {
          const f = a.sql.exec("SELECT n, path, sha, size, chunks, time FROM ex_files WHERE n >= ? ORDER BY n LIMIT 1", st.n).toArray()[0] as any;
          if (!f) { st.phase = "cd"; st.cdStart = st.pos; st.cdN = 0; break; }
          if (st.off < 0) { a.sql.exec("UPDATE ex_files SET off = ? WHERE n = ?", st.pos, f.n); push(localHeader(f.path, wallClock(f.time, st.tz ?? null))); st.off = 0; st.crc = 0; }
          if (st.off < f.size) {
            const data = await readRange(a, user, f, st.off, Math.min(f.size - st.off, PART - bytes));
            reads++;
            st.crc = zlib.crc32(data, st.crc);
            push(data);
            st.off += data.length; bytes += data.length;
          }
          if (st.off >= f.size) {
            push(dataDescriptor(st.crc, f.size));
            a.sql.exec("UPDATE ex_files SET crc = ? WHERE n = ?", st.crc, f.n);
            st.n = f.n + 1; st.off = -1;
          }
          await flush(false);
        }
      }
      if (st.phase === "cd") {
        const rows = a.sql.exec("SELECT n, path, time, crc, size, off FROM ex_files WHERE n >= ? ORDER BY n LIMIT 2000", st.cdN).toArray() as any[];
        for (const r of rows) push(centralHeader(r.path, wallClock(r.time, st.tz ?? null), r.crc, r.size, r.off));
        if (rows.length) st.cdN = rows[rows.length - 1].n + 1;
        if (rows.length < 2000) {
          const count = a.sql.exec("SELECT COUNT(*) AS n FROM ex_files").one().n as number;
          push(end(count, st.cdStart, st.pos - st.cdStart));
          await flush(true);
          await up.complete(st.parts);
          clearExport(a);
          const t = Date.now();
          await env.DB.batch([
            env.DB.prepare("UPDATE exports SET status = 'ready', ready_at = ?, expires_at = ?, bytes = ?, files = ? WHERE id = ? AND user_id = ? AND status = 'running'").bind(t, t + DAY, st.pos, count, st.id, user),
            env.DB.prepare("INSERT INTO audit (user_id, kind, detail, time) VALUES (?, 'export', ?, ?)").bind(user, st.history ? "history" : "latest", t),
          ]);
          return null;
        }
        await flush(false);
      }
      out.save();
      return { state: st };
    }
    case "fail": {
      if (s.uploadId) { try { await env.OBJECTS.resumeMultipartUpload(s.key, s.uploadId).abort(); } catch { /* gone already */ } }
      clearExport(a);
      await env.DB.prepare("UPDATE exports SET status = 'failed' WHERE id = ? AND user_id = ? AND status = 'running'").bind(s.id, user).run();
      return null;
    }
  }
  return null;
}

/** Up to `want` bytes of a file from `off`; less at a chunk's end. */
async function readRange(a: Account, user: string, f: { sha: string; size: number; chunks: string | null }, off: number, want: number): Promise<Uint8Array> {
  let key = blobKey(user, f.sha), at = off, len = want;
  if (f.chunks) {
    const b = a.small(f.chunks, "chunks");
    if (!b) throw new ExportFailed(`chunk list ${f.chunks} isn't stored`);
    const c = decodeChunks(b), cs = P.chunk_size, i = Math.floor(off / cs);
    if (i >= c.chunks.length) throw new ExportFailed(`chunk list ${f.chunks} is short`);
    at = off - i * cs;
    len = Math.min(want, (i === c.chunks.length - 1 ? f.size - i * cs : cs) - at);
    key = blobKey(user, c.chunks[i]);
  }
  const o = await a.x.OBJECTS.get(key, { range: { offset: at, length: len } });
  if (!o) throw new ExportFailed(`${key} isn't stored`);
  const data = new Uint8Array(await o.arrayBuffer());
  if (!data.length) throw new ExportFailed(`${key} is shorter than its tree says`);
  return data;
}

// ---- Removing libraries and accounts (§5.5) ----

/** One library, for good: its Durable Object, its history index, its row. False when there's more to do. */
async function dropLibrary(a: Account, user: string, id: string): Promise<boolean> {
  const env = a.x;
  await env.LIBRARY.get(env.LIBRARY.idFromName(id)).purge(user);
  for (let k = 0; k < 4; k++) {
    const r = await env.DB.prepare("DELETE FROM file_versions WHERE rowid IN (SELECT rowid FROM file_versions WHERE library_id = ? LIMIT 5000)").bind(id).run();
    if ((r.meta.changes ?? 0) < 5000) {
      await env.DB.prepare("DELETE FROM libraries WHERE id = ? AND user_id = ?").bind(id, user).run();
      return true;
    }
  }
  return false;
}

async function drop(a: Account, user: string, s: any): Promise<Step> {
  const libs: string[] = [...s.libs];
  for (let n = 0; libs.length && n < 4; n++) {
    // Still deleted and past the 30 days (not brought back meanwhile).
    const due = await a.x.DB.prepare("SELECT 1 FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NOT NULL AND deleted_at < ?").bind(libs[0], user, Date.now() - 30 * DAY).first();
    if (due && !(await dropLibrary(a, user, libs[0]))) return { state: { libs } };
    libs.shift();
  }
  if (libs.length) return { state: { libs } };
  // Its objects are unreachable now: collect them soon.
  await a.scheduleGc(user, 0, true);
  return null;
}

async function purge(a: Account, user: string, s: any): Promise<Step> {
  const env = a.x;
  switch (s.phase) {
    case "start": {
      const ex = a.job("export");
      if (ex?.state.uploadId) { try { await env.OBJECTS.resumeMultipartUpload(ex.state.key, ex.state.uploadId).abort(); } catch { /* gone already */ } }
      for (const n of ["export", "gc", "drop"] as const) a.dropJob(n);
      clearExport(a);
      a.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
      return { state: { phase: "libraries" } };
    }
    case "libraries": {
      const libs = (await env.DB.prepare("SELECT id FROM libraries WHERE user_id = ? LIMIT 5").bind(user).all<{ id: string }>()).results;
      if (!libs.length) return { state: { phase: "r2", prefix: 0 } };
      for (const l of libs) await dropLibrary(a, user, l.id);
      return { state: s };
    }
    case "r2": {
      const prefixes = [`u/${user}/`, `exports/${user}/`];
      let p: number = s.prefix;
      for (let calls = 0; calls < 30 && p < prefixes.length; calls += 2) {
        const list = await env.OBJECTS.list({ prefix: prefixes[p], limit: 1000 });
        if (!list.objects.length) { p++; continue; }
        await env.OBJECTS.delete(list.objects.map((o) => o.key));
      }
      return { state: p < prefixes.length ? { ...s, prefix: p } : { phase: "rows" } };
    }
    case "rows": {
      const t = Date.now();
      await env.DB.batch([
        env.DB.prepare("DELETE FROM exports WHERE user_id = ?").bind(user),
        env.DB.prepare("DELETE FROM sessions WHERE user_id = ?").bind(user),
        env.DB.prepare("DELETE FROM identities WHERE user_id = ?").bind(user),
        env.DB.prepare("DELETE FROM apple_tokens WHERE user_id = ?").bind(user),
        env.DB.prepare("DELETE FROM audit WHERE user_id = ?").bind(user),
        env.DB.prepare("DELETE FROM users WHERE id = ?").bind(user),
        // The only trace left: that this account id was deleted, and when.
        env.DB.prepare("INSERT INTO audit (user_id, kind, detail, time) VALUES (?, 'account_deleted', '', ?)").bind(user, t),
      ]);
      return "gone";
    }
  }
  return { state: { phase: "start" } };
}

/** In order of priority: an account being deleted does nothing else. */
export const JOBS: Record<JobName, Job> = { purge, drop, export: exportJob, gc };
