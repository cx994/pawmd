// The one Node API used (workerd's nodejs_compat has it natively), without pulling in @types/node.
declare module "node:zlib" {
  export function crc32(data: Uint8Array | string, value?: number): number;
}
