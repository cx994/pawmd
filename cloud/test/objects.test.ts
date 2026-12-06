// The object format is the same here and in Rust: both hash and encode the
// objects of shared/vectors.json (crates/core/src/remote/cloud/tests.rs).
import { describe, expect, it } from "vitest";
import vectors from "../shared/vectors.json";
import { encodeFramed } from "../shared/api";
import { compareNames, decodeTree, encodeChunks, encodeCommit, encodeTree, introduced, objectSha, type Item } from "../shared/objects";

const enc = new TextEncoder();
const blob = (s: string) => objectSha("blob", enc.encode(s));

describe("objects", () => {
  it("hashes like git", async () => {
    expect(await blob("hello\n")).toBe("ce013625030ba8dba906f756967f9e9ca394464a");
  });

  it("encodes the shared vectors byte for byte", async () => {
    const tree = encodeTree([
      { name: "周报.xml", kind: "file", sha: await blob("<doc/>"), size: 6 },
      { name: ".assets", kind: "dir", sha: await objectSha("tree", enc.encode("[]")) },
      { name: "big.bin", kind: "file", sha: await blob("x"), size: 40 << 20, chunks: await objectSha("chunks", enc.encode("{}")) },
      { name: "a \"q\"\n.md", kind: "file", sha: await blob(""), size: 0 },
    ]);
    const commit = encodeCommit({ v: 1, tree: await objectSha("tree", tree), parent: null, device: "d1", device_name: "Mac \u{1f600}", time: 1764000000000, message: "周报 (Mac)", enc: "none", format: 6, app: "0.2.1/macos" });
    const chunks = encodeChunks({ size: 3, sha: await blob("abc"), chunks: [await blob("ab"), await blob("c")] });
    const got: Record<string, unknown> = {};
    for (const [name, kind, bytes] of [["blob", "blob", enc.encode("中文\n")], ["tree", "tree", tree], ["commit", "commit", commit], ["chunks", "chunks", chunks]] as const)
      got[name] = { kind, text: new TextDecoder().decode(bytes), sha: await objectSha(kind, bytes) };
    // `/commit`'s body (and `/changes`' answer): a line of JSON, then the batch framing.
    const b = enc.encode("中文\n");
    got.push = { text: new TextDecoder().decode(encodeFramed({ expect: null, commit: await objectSha("commit", commit) }, [[await objectSha("blob", b), "blob", b]])) };
    expect(got).toEqual(vectors);
  });

  it("sorts names by their UTF-8 bytes", () => {
    // U+FF61 sorts before U+1F600 in UTF-8, after it in UTF-16.
    expect(compareNames("｡", "\u{1f600}")).toBeLessThan(0);
    expect(["b", "a", "\u{1f600}", "｡"].sort(compareNames)).toEqual(["a", "b", "｡", "\u{1f600}"]);
  });

  it("refuses bad trees", () => {
    const s = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
    for (const bad of [
      [{ name: "b", kind: "file", sha: s, size: 0 }, { name: "a", kind: "file", sha: s, size: 0 }],
      [{ name: "a/b", kind: "file", sha: s, size: 0 }],
      [{ name: "..", kind: "dir", sha: s }],
      [{ name: "a", kind: "file", sha: s }],
      [{ name: "a", kind: "dir", sha: s, size: 1 }],
      [{ name: "a", kind: "file", sha: "nope", size: 1 }],
    ]) expect(() => decodeTree(enc.encode(JSON.stringify(bad)))).toThrow();
  });

  it("lists what a tree adds over its parent", async () => {
    const trees = new Map<string, Item[]>();
    const put = async (items: Item[]) => { const b = encodeTree(items); const s = await objectSha("tree", b); trees.set(s, decodeTree(b)); return s; };
    const sub = await put([{ name: "x.md", kind: "file", sha: await blob("x"), size: 1 }]);
    const r1 = await put([{ name: "d", kind: "dir", sha: sub }, { name: "a.md", kind: "file", sha: await blob("a"), size: 1 }]);
    const r2 = await put([{ name: "d", kind: "dir", sha: sub }, { name: "a.md", kind: "file", sha: await blob("a2"), size: 2 }]);
    const need = await introduced(r2, r1, async (s) => trees.get(s)!);
    expect(need).toEqual([[r2, "tree"], [await blob("a2"), "blob"]]);
  });
});
