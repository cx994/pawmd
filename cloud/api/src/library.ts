// One Durable Object per library (docs/design/cloud-sync.md §5.1): its
// head, moved only by compare-and-swap (one at a time, as calls to one
// object are), its commit log, and the devices listening for changes on
// hibernating WebSockets. Each log row also keeps the size and file count
// of its commit's tree, so the account page and a restore know them
// without walking the tree.

import { DurableObject } from "cloudflare:workers";
import { P, type Head, type Live, type LogEntry } from "../../shared/api";
import type { Env } from "./env";
import type { PathChange } from "./account";

export type Moved =
  | { ok: true; head: Head; entry: LogEntry; changes: PathChange[]; bytes: number; files: number }
  | { ok: false; code: "head_moved" | "missing_objects" | "bad_object" | "upgrade_required" | "rate_limited" | "not_found"; message: string; head?: Head; missing?: string[]; retry_after?: number };

/** What thinning (§5.2) left: every commit still in the log, the head first, and the seqs it removed. */
export interface Thinned { head: string | null; retained: string[]; removed: number[] }

const HOUR = 3_600_000, DAY = 24 * HOUR;

/**
 * Which log rows the retention rule keeps (§5.2): the head, every commit of
 * the last 30 days, the newest of each hour up to a year, the newest of each
 * day beyond. `rows` newest first, `at` the server's time of the move.
 */
export function thin(rows: { seq: number; at: number }[], now: number): { keep: number[]; drop: number[] } {
  const keep: number[] = [], drop: number[] = [];
  const seen = new Set<string>();
  rows.forEach((r, i) => {
    let bucket: string | null = null;
    if (i > 0 && r.at < now - 30 * DAY) bucket = r.at < now - 365 * DAY ? `d${Math.floor(r.at / DAY)}` : `h${Math.floor(r.at / HOUR)}`;
    if (bucket === null || !seen.has(bucket)) { if (bucket) seen.add(bucket); keep.push(r.seq); }
    else drop.push(r.seq);
  });
  return { keep, drop };
}

export class Library extends DurableObject<Env> {
  sql: SqlStorage;
  private gone = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS log (
        seq INTEGER PRIMARY KEY, commit_sha TEXT NOT NULL, parent TEXT, time INTEGER NOT NULL,
        device_name TEXT NOT NULL, message TEXT NOT NULL, device TEXT NOT NULL DEFAULT '', at INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v);`);
    const cols = new Set(this.sql.exec("PRAGMA table_info(log)").toArray().map((r) => r.name as string));
    if (!cols.has("bytes")) this.sql.exec("ALTER TABLE log ADD COLUMN bytes INTEGER NOT NULL DEFAULT 0; ALTER TABLE log ADD COLUMN files INTEGER NOT NULL DEFAULT 0;");
    this.sql.exec("CREATE INDEX IF NOT EXISTS log_commit ON log(commit_sha)");
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(JSON.stringify({ type: "ping" }), JSON.stringify({ type: "pong" })));
  }

  private get(k: string): any { return this.sql.exec("SELECT v FROM meta WHERE k = ?", k).toArray()[0]?.v ?? null; }
  private set(k: string, v: unknown) { this.sql.exec("INSERT OR REPLACE INTO meta (k, v) VALUES (?, ?)", k, v); }

  head(): Head {
    if (this.gone) return { commit: null, seq: 0 };
    const r = this.sql.exec("SELECT seq, commit_sha FROM log ORDER BY seq DESC LIMIT 1").toArray()[0];
    return r ? { commit: r.commit_sha as string, seq: r.seq as number } : { commit: null, seq: 0 };
  }

  /** The library's owner, set by its first head move; another account's calls are refused. */
  private owns(user: string): boolean {
    const owner = this.get("user");
    return owner === null || owner === user;
  }

  /** Moves the head from `expect` to `commit` once the account confirms the commit is whole. */
  async move(user: string, expect: string | null, commit: string, device: string): Promise<Moved> {
    if (this.gone) return { ok: false, code: "not_found", message: "no such library" };
    if (!this.owns(user)) return { ok: false, code: "bad_object", message: "not this account's library" };
    if (this.get("user") === null) this.set("user", user);
    const head = this.head();
    if (head.commit !== expect) return { ok: false, code: "head_moved", message: "another device synced first", head };
    // At most COMMITS_PER_WINDOW head moves per window.
    const since = Date.now() - P.commit_window_seconds * 1000;
    const recent = this.sql.exec("SELECT COUNT(*) AS n, MIN(at) AS first FROM log WHERE at > ?", since).one();
    if ((recent.n as number) >= P.commits_per_window) {
      const wait = Math.max(1, Math.ceil(((recent.first as number) - since) / 1000));
      return { ok: false, code: "rate_limited", message: "too many changes at once", retry_after: wait };
    }
    const account = this.env.ACCOUNT.get(this.env.ACCOUNT.idFromName(user));
    const v = await account.verify(commit, expect, user);
    if (!v.ok) return { ok: false, code: v.code, message: v.message, missing: v.missing };
    // The head may have moved while the account was checking (calls interleave at awaits).
    const now = this.head();
    if (now.commit !== expect) return { ok: false, code: "head_moved", message: "another device synced first", head: now };
    const prev = this.sql.exec("SELECT bytes, files FROM log WHERE seq = ?", now.seq).toArray()[0];
    const bytes = Math.max(0, ((prev?.bytes as number) ?? 0) + v.bytes), files = Math.max(0, ((prev?.files as number) ?? 0) + v.files);
    const seq = now.seq + 1;
    this.sql.exec("INSERT INTO log (seq, commit_sha, parent, time, device_name, message, device, at, bytes, files) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
      seq, commit, v.parent, v.time, v.device_name, v.message, device, Date.now(), bytes, files);
    const moved: Head = { commit, seq };
    const msg: Live = { type: "head", ...moved };
    for (const ws of this.ctx.getWebSockets()) {
      if (this.ctx.getTags(ws).includes(`device:${device}`)) continue;
      try { ws.send(JSON.stringify(msg)); } catch { /* closing */ }
    }
    return { ok: true, head: moved, entry: { seq, commit, parent: v.parent, time: v.time, device_name: v.device_name, message: v.message }, changes: v.changes, bytes, files };
  }

  /**
   * Restores the whole library to `commit` (§5.2): a new commit on top of the
   * head whose tree is that commit's, so history is never rewritten. Only a
   * commit in this library's log can be restored.
   */
  async restore(user: string, commit: string, device: string, deviceName: string): Promise<Moved | { ok: true; head: Head; unchanged: true }> {
    if (this.gone || this.get("user") === null || !this.owns(user)) return { ok: false, code: "not_found", message: "no such library" };
    if (!this.sql.exec("SELECT 1 FROM log WHERE commit_sha = ? LIMIT 1", commit).toArray().length)
      return { ok: false, code: "not_found", message: "that version isn't in this library's history" };
    const head = this.head();
    const account = this.env.ACCOUNT.get(this.env.ACCOUNT.idFromName(user));
    const made = await account.restoreCommit(commit, head.commit, device, deviceName);
    if (!made.ok) return { ok: false, code: made.code, message: made.message };
    if (made.sha === null) return { ok: true, head, unchanged: true };
    return this.move(user, head.commit, made.sha, device);
  }

  log(before: number, limit: number): LogEntry[] {
    if (this.gone) return [];
    return this.sql.exec("SELECT seq, commit_sha, parent, time, device_name, message FROM log WHERE seq < ? ORDER BY seq DESC LIMIT ?", before, limit)
      .toArray().map((r) => ({ seq: r.seq as number, commit: r.commit_sha as string, parent: r.parent as string | null, time: r.time as number, device_name: r.device_name as string, message: r.message as string }));
  }

  /** Every commit in the log, oldest first, with its time: for an export with history. */
  commits(user: string): { commit: string; time: number }[] {
    if (this.gone || !this.owns(user)) return [];
    return this.sql.exec("SELECT commit_sha, time FROM log ORDER BY seq").toArray().map((r) => ({ commit: r.commit_sha as string, time: r.time as number }));
  }

  /** Applies the retention rule and lists what is left, for garbage collection. */
  thin(user: string, now: number): Thinned {
    if (this.gone || !this.owns(user)) return { head: null, retained: [], removed: [] };
    const rows = this.sql.exec("SELECT seq, at FROM log ORDER BY seq DESC").toArray() as { seq: number; at: number }[];
    const { drop } = thin(rows, now);
    for (let i = 0; i < drop.length; i += 90) {
      const part = drop.slice(i, i + 90);
      this.sql.exec(`DELETE FROM log WHERE seq IN (${part.map(() => "?").join(",")})`, ...part);
    }
    const retained = this.sql.exec("SELECT commit_sha FROM log ORDER BY seq DESC").toArray().map((r) => r.commit_sha as string);
    return { head: retained[0] ?? null, retained, removed: drop };
  }

  /** Removes everything: the library was deleted for good, or its account was. */
  async purge(user: string): Promise<boolean> {
    if (!this.gone && !this.owns(user)) return false;
    for (const ws of this.ctx.getWebSockets()) { try { ws.close(4410, "deleted"); } catch { /* closed */ } }
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    this.gone = true;
    return true;
  }

  /** Those sessions were ended (ops.revokeSessions): their feeds close, and coming back takes a sign-in. */
  signedOut(sessions: string[]) {
    const tags = new Set(sessions.map((s) => `session:${s}`));
    for (const ws of this.ctx.getWebSockets()) {
      if (this.ctx.getTags(ws).some((t) => tags.has(t))) try { ws.close(4401, "signed out"); } catch { /* closed */ }
    }
  }

  /** The live feed: a WebSocket tagged with the device and the session, so its own moves aren't echoed back. */
  async fetch(req: Request): Promise<Response> {
    if (req.headers.get("Upgrade") !== "websocket") return new Response("expected a WebSocket", { status: 426 });
    const q = new URL(req.url).searchParams;
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server, [`device:${q.get("device") ?? ""}`, `session:${q.get("session") ?? ""}`]);
    server.send(JSON.stringify({ type: "head", ...this.head() } satisfies Live));
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, m: string | ArrayBuffer) {
    if (m === JSON.stringify({ type: "ping" })) ws.send(JSON.stringify({ type: "pong" }));
  }

  async webSocketClose(ws: WebSocket, code: number) { try { ws.close(code, "bye"); } catch { /* already */ } }
}
