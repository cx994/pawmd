// Sign-in attempts per address (protocol.json `auth_per_ip_per_minute`): one small Durable
// Object per address, named by the address's hash (never the address itself), holding one
// token bucket. It forgets itself two minutes after the last attempt.

import { DurableObject } from "cloudflare:workers";
import { P } from "../../shared/api";
import type { Env } from "./env";
import { fail, sha256hex } from "./http";

export class Limiter extends DurableObject<Env> {
  /** False when the address has spent its attempts for now. */
  async take(capacity: number, periodMs: number): Promise<boolean> {
    const t = Date.now();
    const b = (await this.ctx.storage.get<[number, number]>("b")) ?? [capacity, t];
    const tokens = Math.min(capacity, b[0] + ((t - b[1]) / periodMs) * capacity);
    const ok = tokens >= 1;
    await this.ctx.storage.put("b", [ok ? tokens - 1 : tokens, t]);
    await this.ctx.storage.setAlarm(t + 2 * periodMs);
    return ok;
  }
  async alarm() { await this.ctx.storage.deleteAll(); }
}

/** The address a request came from, as Cloudflare's edge sets it; null where there is none (tests, a service binding). */
export const clientIp = (req: Request): string | null => req.headers.get("CF-Connecting-IP");

/** The address's hash, for the audit log and the limiter's name. */
export const ipHash = async (ip: string) => (await sha256hex(`quiet-ip:${ip}`)).slice(0, 32);

/**
 * Fails `rate_limited` past `auth_per_ip_per_minute` sign-ins from one address. Without an
 * address (only possible off the edge) nothing is counted.
 */
export async function limitSignIn(env: Env, ip: string | null) {
  if (!ip) return;
  const stub = env.LIMITER.get(env.LIMITER.idFromName(`sign-in:${await ipHash(ip)}`));
  if (!(await stub.take(P.auth_per_ip_per_minute, 60_000))) fail("rate_limited", "too many sign-ins from this network; try again in a minute", { retry_after: 60 });
}
