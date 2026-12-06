#!/usr/bin/env python3
"""Library templates for the perf harness (README.md). All content is synthetic and
deterministic; the runner copies a template per version and run, never opening it in place.

    python3 tools/perf/launch/fixtures.py <dir> [name ...]

empty       an empty folder: the first launch puts the bundled guides in it
notes-1k    1,000 Markdown notes in nested folders (gen_library.py --vault 1000)
notes-10k   10,000 Markdown notes in nested folders (gen_library.py --vault 10000)
flat-10k    one folder of 10,000 short notes: the folder page and sidebar list test
normal      one 3,000-word Markdown note (Normal.md) with headings, lists and a table
md-100mb    one 100 MB Markdown file (Big.md) of ordinary notes: headings, paragraphs,
            lists, quotes, code and small tables, a third of it Chinese
"""
import os, random, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
WORDS = ("the and of to in that it with as for was on are be this by from at or have an they which one you were all we "
         "when there can more if no out so said what up its about into than them only other new some could time these two may "
         "first then do any like my now over such our man me even most made after also did many before must through back years "
         "where much your way well down should because each just those people how too little state good very make world still "
         "own see men work long get here between both life being under never day same another know while last might us great "
         "old year off come since against go came right used take three light water city river mountain garden house field "
         "morning evening silence letter window table paper story reason answer question number system program question").split()
CJK = "我们团队产品设计研发用户编辑器数据层搜索结果排序规则离线状态保存逻辑块级菜单交互评论提及通知节奏权限模型边界模板中心分类方式图片上传压缩参数"


def sentence(R, lo=6, hi=22):
    w = [R.choice(WORDS) for _ in range(R.randint(lo, hi))]
    return " ".join(w).capitalize() + R.choice(".....;?!")


def cjk(R, lo, hi):
    return "".join(R.choice(CJK) for _ in range(R.randint(lo, hi))) + "。"


def paragraph(R, zh):
    if zh:
        return "".join(cjk(R, 12, 40) for _ in range(R.randint(2, 6)))
    return " ".join(sentence(R) for _ in range(R.randint(2, 6)))


def block(R, i):
    """One ordinary Markdown block, as in everyday notes."""
    zh = R.random() < 0.33
    r = R.random()
    if i % 40 == 0:
        return f"# {sentence(R, 2, 5).rstrip('.;?!')} {i // 40}"
    if r < 0.08:
        return f"## {sentence(R, 2, 6).rstrip('.;?!')}"
    if r < 0.18:
        return "\n".join(f"- {sentence(R, 3, 12)}" for _ in range(R.randint(2, 6)))
    if r < 0.24:
        return "\n".join(f"{k + 1}. {sentence(R, 3, 12)}" for k in range(R.randint(2, 5)))
    if r < 0.27:
        return "\n".join(f"- [{' x'[R.random() < .4]}] {sentence(R, 3, 9)}" for _ in range(R.randint(2, 5)))
    if r < 0.30:
        return "> " + paragraph(R, zh)
    if r < 0.32:
        body = "\n".join(f"    let v{k} = compute({k}, {R.randint(1, 99)});" for k in range(R.randint(3, 10)))
        return "```rust\nfn example() {\n" + body + "\n}\n```"
    if r < 0.33:
        rows = [f"| {R.choice(WORDS)} | {R.randint(1, 999)} | {sentence(R, 2, 5)} |" for _ in range(R.randint(3, 8))]
        return "| Name | Count | Note |\n| --- | ---: | --- |\n" + "\n".join(rows)
    return paragraph(R, zh)


def markdown(path, size, seed):
    R = random.Random(seed)
    n, i = 0, 0
    with open(path, "w") as f:
        while n < size:
            b = block(R, i) + "\n\n"
            f.write(b)
            n += len(b.encode())
            i += 1


def flat(out, n):
    d = os.path.join(out, "All notes")
    os.makedirs(d, exist_ok=True)
    R = random.Random(10000)
    for i in range(n):
        with open(os.path.join(d, f"Note {i + 1:05d}.md"), "w") as f:
            f.write(f"# Note {i + 1:05d}\n\n{paragraph(R, R.random() < .3)}\n")


def make(root, name):
    out = os.path.join(root, name)
    if os.path.exists(out):
        print(f"{out} exists, kept")
        return
    os.makedirs(out)
    if name in ("notes-1k", "notes-10k"):
        subprocess.run([sys.executable, os.path.join(HERE, "..", "gen_library.py"), "--vault", name == "notes-1k" and "1000" or "10000", out], check=True)
    elif name == "flat-10k":
        flat(out, 10000)
    elif name == "normal":
        markdown(os.path.join(out, "Normal.md"), 20_000, 3000)
    elif name == "md-100mb":
        markdown(os.path.join(out, "Big.md"), 100 * 1024 * 1024, 100)
    elif name != "empty":
        sys.exit(f"unknown fixture {name}")
    print(f"made {out}")


ALL = ["empty", "notes-1k", "notes-10k", "flat-10k", "normal", "md-100mb"]
if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    for name in sys.argv[2:] or ALL:
        make(sys.argv[1], name)
