# 云同步上线前安全审查

按 [cloud-sync.md](cloud-sync.md) 第 10 节的表逐项审查。2026-12-03，分支 `claude/cloud-security-a241db`（基于 `feat/cloud-web-client` b231ee55），另看了 `feat/cloud-sync` 上对应目录的差异（c5ac908b：分批首次下载、`write_parts`、`SyncHere`）。

做法：只读审查代码；在本地 workerd（vitest）里写测试复现；对 staging 只用两个一次性测试账号（`sec-review-a/b@example.com`，经 `test:` 登录）发了几十个请求，探测完删库、退出登录。没碰正式域名，没碰真实账号。正式环境的 Worker 还没部署（`wrangler secret list --env prod` 报 Worker 不存在），所以 prod 的项只能按代码和配置判断。

严重度：**高**＝上线前必须修；**中**＝封闭测试前修或明确接受；**低**＝记下，排期修；**通过**＝符合表里的措施。

## 结论

服务端的租户隔离做得扎实：每个路由先按会话的 `user_id` 取库，R2 键带 `u/<user_id>/`，小对象在各账号自己的 Durable Object 里，没有跨账号去重，所以也没有「别人有没有这个文件」的探测口。staging 上 B 账号对 A 的库和对象发的 11 个请求全部 404 或空。OAuth 流程（state、PKCE S256、nonce、aud、iss、exp、回环端口只认带 state 的那一次回调）都对。`quietmd://` 只做导航，下载写盘前有 `safe_path`，桌面端没有路径穿越。

问题集中在网页那一侧：退出登录清不干净、读请求的 CSRF 防线有个口子、`/v1` 的响应缺安全头；另外表里有两项措施（按设备作废会话、按 IP 限制登录）还没实现，日志会记下文件名。其中五项小的已在本分支修好并加了测试（见「本分支已修」），没有部署。

## 上线前必须修

| # | 问题 | 状态 |
|---|---|---|
| H1 | 从账号页退出登录，云端文件夹的副本（OPFS）、侧栏截图和账号行（localStorage）都留在浏览器里，下一个人不登录也能打开 | **本分支已修**（`Clear-Site-Data`），待部署 |
| H2 | 退出登录不删 `quiet.snap`：侧栏截图（文件夹名、文件名、名字、邮箱、头像）留在 localStorage，下一个打开的人在骨架屏上能看到 | **本分支已修**，待部署 |
| H3 | 没有封闭测试的准入名单：正式域名一开，任何 Google 账号都能注册，每个送 2 GiB | **本分支已修**（第二轮），待部署 |
| H4 | 不能按设备作废会话，也没有「退出所有设备」：电脑丢了只能删账号 | **本分支已修**（第二轮），待部署 |
| H5 | 日志里有文件名：`GET /v1/libraries/:id/history?path=<文件路径>` 的地址进 Workers Logs（`observability.enabled`），违反「不记文件名」 | **本分支已修**（第二轮），待部署 |
| H6 | 登录接口没有按 IP 限流：`protocol.json` 定义了 `auth_per_ip_per_minute: 20`，代码里没用 | **本分支已修**（第二轮，另有 WAF 规则建议），待部署 |

H3–H6 和 D1 在第二轮（2026-12-04）修了，见文末「第二轮」。另外上线前还要确认：正式环境 api Worker **不设** `TEST_AUTH_SECRET`（代码现在也挡住了，见 F1）、法律页联系邮箱（已知）。

## 逐项审查

### 1. 会话 token 被盗

| 措施 | 结果 |
|---|---|
| 存钥匙串 | **通过**。桌面和 CLI 用 `keyring`（服务名 + API 主机），钥匙串不可用（无 Secret Service 的 Linux）时退到 `<数据目录>/cloud/<host>/session`，chmod 600。网页版 token 只在 HttpOnly 的 `__Host-` cookie 里，页面和 Worker 都拿不到。 |
| 库里只存哈希 | **通过**。`sessions.token_hash` 是 SHA-256；导出的一次性链接也只存哈希。token 128×2 位随机。 |
| 按设备单独作废 | **未实现（H4）**。只有作废当前会话（`POST /v1/auth/logout`、网页退出）。没有列出会话的接口，账号页也没有设备列表。 |
| 一键全部作废 | **未实现（H4）**。只有删账号会作废全部会话。 |

- **L1 低**：钥匙串不可用时的文件写法是先 `write_atomic`（临时文件按默认 umask 建，通常 644）再 chmod 600，中间有个短窗口其他本机用户可读。修法：临时文件建时就用 0600（`OpenOptions::mode`）。
- **L2 低**：桌面 `app` 会话 365 天、按使用滑动续期；网页 cookie 的 `Max-Age` 固定 30 天而服务端会话滑动续期，两者不一致（只影响体验，不是漏洞）。
- 服务端对 `/v1/auth/google` 不校验 nonce（桌面的 nonce 只在客户端校验）：拿到用户的 Google id_token（一小时有效）就能换一个 365 天的会话。id_token 只经 TLS 在 Google 和本机之间走，风险低，记下即可。

### 2. 越权访问（IDOR）

**通过。**

- 代码：`inLibrary` 先 `SELECT … WHERE id = ? AND user_id = ? AND deleted_at IS NULL`，不中就 404；之后所有操作都用这个 id。对象读写都经会话账号的 Account DO 和 `u/<user_id>/` 前缀。`/changes` 的 `from`/`to` 只在本账号的对象里找。`restore` 只认本库日志里的提交。Library DO 自己也记 owner（首次 move 写入），挡住别的账号。导出按 `(id, user_id)` 查，下载链接只认 token 哈希。web Worker 调 `Internal` 只传自己 cookie 会话里的 user_id。
- staging 探测：B 对 A 的 `GET/PATCH/DELETE 库`、`head`、`log`、`history`、`undelete`、`restore`、`GET 对象`、`objects/batch` 全部 404 或空，`objects/missing` 对 A 的 sha 回答「缺」（没有存在性泄露）。
- 新加测试：`cloud/test/security.test.ts`「keeps one account out of another's libraries and objects」覆盖 13 个请求。原有 `lifecycle.test.ts` 也有租户检查。

### 3. OAuth

**通过。**

| 项 | 网页（`cloud/web/src/index.ts`） | 桌面 / CLI（`crates/core/src/remote/cloud/signin.rs`） |
|---|---|---|
| state | 32 字节随机，放 10 分钟的 `__Host-quiet_oauth` cookie，回调比对 | 32 字节随机，回调不带对的 state 一律 404，端口继续等 |
| PKCE S256 | ✓ | ✓ |
| nonce | ✓，服务端比对 id_token 里的 nonce | ✓，客户端比对（见 1） |
| aud / iss / exp | `jose.jwtVerify`，aud 是两个客户端 id，iss 两种写法，exp 由 jose 查 | 同一个服务端校验 |
| `email_verified` | ✓ | ✓ |
| 回环端口 | — | 只绑 `127.0.0.1`，随机端口，只接受一次带对 state 的回调，10 分钟超时 |
| 跳转 | `safeNext` 只许本站路径，`//` 开头的不行 | 固定跳 `<app>/signed-in` |

账号以 Google 的 `sub` 标识，邮箱变了只更新显示。

### 4. 网页

| 措施 | 结果 |
|---|---|
| CSP 不允许内联脚本 | **通过**。客户端页 `script-src 'self' 'wasm-unsafe-eval'`，其余页面 `default-src 'none'`、没有脚本；都有 `frame-ancestors 'none'`、`base-uri 'none'`、`form-action 'self'`、`object-src 'none'`，外加 X-Frame-Options、nosniff、Referrer-Policy、HSTS。staging 实测头和代码一致。 |
| `__Host-` cookie | **通过**。`__Host-quiet_session`：HttpOnly、Secure、SameSite=Lax、Path=/，只认 `kind = 'web'` 的会话（桌面 token 塞进 cookie 无效，已有测试）。 |
| 改动类请求校验 Origin | **通过，但读请求有口子（F2，已修）**。 |
| 删除要二次确认 + 10 分钟内登录 | **账号页通过，`/v1` 绕过（F3，已修）**。 |

- **F2 中（本分支已修）**：读请求的 CSRF。`webToken` 对没有 Origin 的 GET 一律收 cookie，注释说「别的站发不出协议头」，但 `index.ts` 允许协议号放在 query（`?protocol=1`，本是给 WebSocket 用的）。于是别的站放一个链接 `app.quiet.md/v1/…?protocol=1`，顶层导航会带上 Lax cookie 被接受。读到的内容攻击者拿不到（没有 CORS），但 GET 并非都无副作用：`GET /v1/me/export/:id` 每次都换一个新的下载 token，旧链接作废。修法：协议号只在 WebSocket 升级请求里可以放 query；没有 Origin 的读请求，浏览器标了 `Sec-Fetch-Site` 且不是 `same-origin`/`none` 的也拒。网页客户端只有 WebSocket 用 query（`web/sync-worker.js`），其余都发头，不受影响。
- **F3 中（本分支已修）**：账号页删账号要求 10 分钟内登录过，但同一个 cookie 经 `/v1` 发 `DELETE /v1/me`（带 Origin、写对邮箱）就能删，不看登录时间。修法：带 cookie 的 `DELETE /v1/me` 一律 403，网页只能走账号页（网页客户端本来就不调这个接口）。桌面 / CLI 用 bearer 删账号仍只要邮箱确认，按设计如此。
- **F4 低（本分支已修）**：api Worker 的响应（JSON、对象字节）没有 nosniff 和 CSP。网页客户端经 `app.quiet.md/v1/*` 拿这些响应，等于在 app 的源下返回用户上传的任意字节（`application/octet-stream`）。现在主流浏览器不会把 octet-stream 嗅探成 HTML，但没理由赌。修法：所有响应（WebSocket 101 除外）加 `X-Content-Type-Options: nosniff` 和 `Content-Security-Policy: default-src 'none'; sandbox; frame-ancestors 'none'`。
- **L3 低**：HSTS 没有 `includeSubDomains`（`quiet.md` 下还有官网、stats 等），可在全站都确认 HTTPS 后加上并考虑 preload。
- 观察：staging 上 `POST /auth/test` 现在总是跳到 `/?error=google`（同一个密钥直接调 api 的 `/v1/auth/google` 能登录），像是 web Worker 部署的版本和 api 不一致。不是安全问题，但网页端的自动化测试会因此失效，建议重新部署后再看。

### 5. 上传

**通过。** 每个对象按 `<kind> <len>\0` 前缀的 SHA-1 校验，不对就 400；单请求 32 MB、树/提交/分块列表 4 MB、单次最多 40 个对象；每账号每小时 2 GiB 上传令牌桶；R2 里只当字节存，服务端只解码树、提交、分块列表三种 JSON（有校验，`validName` 拒 `/`、`\0`、`.`、`..`），不解析文件内容。对象响应现在加了 nosniff + sandbox（F4）。

### 6. 资源耗尽

| 措施 | 结果 |
|---|---|
| 限流 | 已登录请求每账号每分钟 600 个；上传每小时 2 GiB；提交每 10 秒 20 次；导出每天 5 次。**未登录的接口没有限流（H6）**：`/v1/auth/google`、`/auth/google/callback`、`/auth/test`、`/v1/status`、导出下载。`auth_per_ip_per_minute` 定义了没用；`audit.ip_hash` 从没写过。 |
| 配额 | 每账号 2 GiB，在账号 DO 里原子地算，上传、批量都是全有或全无。**但注册不设限（H3）**：每个 Google 账号都能开一个 2 GiB 的账号。 |
| 单请求体上限 | ✓ 32 MB，先看 Content-Length 再看实际字节。 |
| DO 提交频率 | ✓ 每库每 10 秒 20 次。 |

- **M1 中**：每账号建库数量不限（600 次/分钟 ≈ 每天 86 万个库），每个库一行 D1 加一个 DO。修法：每账号设上限（如 200 个，含 30 天内删除的）。
- **M2 中**：`max_file_bytes`（1 GiB）和 `max_files_per_library`（50 万）只在 `/v1/me` 里告诉客户端，服务端不检查。配额兜底，所以不会超额占空间，但一个库可以有远超 50 万个文件，`/changes`、导出、GC 的分步成本会跟着涨。修法：在 `Account.verify` 里按树的文件数和单文件大小拒绝。
- **L4 低**：WebSocket（`/live`）每账号连接数不限，每个连接占 DO 的休眠槽；过期会话行从不清理，`sessions` 表只增不减。
- 建议在 Cloudflare 面板给 `/v1/auth/*`、`/auth/*` 配 WAF 限流规则作为 H6 的第一步，免费计划有一条规则可用。

### 7. 导出和注销

**通过。** 导出写进 `exports/<user_id>/`，下载链接一次有效、24 小时过期、`no-store`、按 `(id, user_id)` 查，每次查看状态都换新 token；Cron 清过期的。注销：先在一个批次里标记账号、作废全部会话，再由账号 DO 分步删库、删 R2 两个前缀、删 D1 各表的行，最后只在 `audit` 留一条「这个 id 已删除」。注销中的账号登录会被拒。

- **L5 低**：导出 zip 里的文件名来自树里的名字，`validName` 不拒反斜杠，`a\..\..\x` 这样的名字在一些 Windows 解压工具里会被当成路径。只有本账号自己写进去的名字才会出现，风险低。修法：zip 里的路径各段过一遍 `safe_path` 同样的规则，不合格的改名。
- **L6 低**：注销开始后已经通过鉴权、还在传的请求，可能在 R2 清理之后写进对象，留下孤儿对象。GC 不会再看这个账号。修法：purge 的最后再扫一遍 `u/<user_id>/`。

### 8. 日志隐私

- **H5 高**：两个 Worker 都开了 `observability.enabled`，Workers Logs 的调用日志会记请求地址。`GET /v1/libraries/:id/history?path=<相对路径>` 把文件名放在 query 里，导出下载的一次性 token 放在路径里（`/v1/exports/:id/:token`，用过即废，风险小）。和设计里「日志里只记路由、状态码、耗时、user_id 的哈希，不记文件名」不符。修法：`history` 改成 `POST`，路径放请求体（两端一起改：`cloud/shared/api.ts`、`crates/core/src/remote/cloud/api.rs`）；同时在面板确认调用日志是否也记了请求头（`Cookie`、`Authorization` 是否脱敏），没把握就关掉 invocation logs，只留 `console.*`，并按设计配 Logpush。
- `console.error` 只打错误对象，不含请求内容。设计里的「user_id 哈希化」「Logpush 写 R2 保留 30 天」还没配。
- 桌面本机日志会写文件夹路径（本机文件，可以接受），不写 token。

### 9. 员工访问

不是代码能保证的事。建议上线前：Cloudflare 账号开 2FA、只留维护者；把「处理事故时看用户内容要留记录」写进运维文档（`audit` 表现在只记账号级事件，没有员工操作）。

### 10. 依赖

- `cloud/package-lock.json` 锁版本；`npm audit --omit=dev` 0 个漏洞（2026-12-03）。`@cloudflare/vitest-pool-workers` 已改名为 `@cloudflare/vitest-plugin`，只是开发依赖。
- Rust 侧本机没有 `cargo-audit` / `cargo-deny`，没跑。建议 CI 加一项 `cargo deny check advisories`。

### 11. 密钥

**通过。** staging：api 只有 secret `TEST_AUTH_SECRET`，web 只有 secret `GOOGLE_WEB_CLIENT_SECRET`；`vars` 里只有公开的客户端 id、域名、环境名。仓库里搜不到密钥。桌面客户端的 Google secret 按 Google 对桌面客户端的规定不算机密，编译时注入、不进仓库。

- **F1 中（本分支已修）**：测试登录的开关是 `ENVIRONMENT !== "prod"`（api 和 web 两处）。只要正式环境的 `ENVIRONMENT` 漏设或写错（比如 `production`），再误放了 `TEST_AUTH_SECRET`，任何知道密钥的人就能以任意邮箱登录。改成白名单：只有 `staging`、`dev` 认 `test:` 登录，web 的 `/auth/test` 也只在这两个环境存在。加了测试：`prod`、空串、`production`、`Staging` 都拒。上线前仍要确认 prod 不设这个 secret。

### 12. 传输和存储

**通过。** 全程 HTTPS + HSTS；桌面只在 `QUIET_CLOUD_API` 指向 `http://`（本机 `wrangler dev`）时用明文。R2、D1、DO 由 Cloudflare 静态加密，没有端到端加密，隐私政策里要写明（设计已注明）。

## 网页客户端的本机数据

| 存在哪 | 是什么 | 客户端里「退出登录」 | 账号页「Sign out」 | 会话过期 / 被别处作废 |
|---|---|---|---|---|
| OPFS `quiet/` | 打开过的云端文件夹全文、只在本浏览器的文件夹、同步状态、设备 id | 删（`sync-worker.js` `sign_out`） | **原来不删（H1）** → 现在 `Clear-Site-Data` 删 | 留着（设计：离线可读） |
| localStorage `quiet.shell` | 文件夹名、名字、邮箱、头像地址 | 删 | **原来不删（H1）** → 现在删 | 留着 |
| localStorage `quiet.snap` | 侧栏截图（webp，含文件夹名、文件名、账号行） | **原来不删（H2）** → 现在删 | **原来不删** → 现在删 | 留着 |
| Service Worker 缓存 | 只有页面壳（登录与否同一份）和带哈希名的静态文件，无用户数据 | `Clear-Site-Data` 删 | 同左 | 留着（无害） |
| HTTP 缓存 | `GET /v1/objects/:sha` 的响应 `private, max-age=31536000, immutable` | `Clear-Site-Data` 删 | 同左 | 留着 |

- **H1 / H2（本分支已修）**：web Worker 的 `/auth/sign-out` 和删账号成功的跳转加 `Clear-Site-Data: "cache", "storage"`，浏览器会清掉本站的 OPFS、localStorage、Service Worker 和 HTTP 缓存；客户端的 `sign_out_now` 另外显式删 `quiet.snap`（给不支持这个头的浏览器）。注意：`"storage"` 也会删「只在本浏览器的文件夹」，这和客户端原来的退出行为（整个 `quiet/` 目录删掉）一致。
- **待决策 D1**：会话过期或在别处被作废（包括别的设备上删了账号）时，浏览器里的副本照旧能离线打开。这是设计里「离线也能打开上次的副本」的代价。共用电脑上，用户没点退出就关了标签页，副本会一直留着。可选：维持现状；或收到 401 时提示「这台电脑上还有副本，要清除吗」；或账号删除后（403 `forbidden` / 账号不存在）直接清。建议后两者至少做一个。**用户 2026-12-04 选「完整删掉」，第二轮已做**，见文末。

## 桌面端

- **令牌存储**：见 1。
- **`quietmd://` 深链接（`crates/core/src/app_url.rs`）**：**通过**。只有 `open` 一个动作；参数白名单、重复参数拒、id 只许 `[A-Za-z0-9._:-]` 且不超过 200、块引用要能解析、链接长度不超过 2048；处理方（`src/local_files.rs` `open_link`）只按 id 在已打开的条目里找，找不到就提示，不读写文件、不开外部程序。`quietmd://open` 只把应用带到前台。
- **下载文件名和路径穿越**：**通过**。远端来的路径在写盘前都过 `remote::safe_path`（拒空段、`.`、`..`、反斜杠、冒号、Windows 保留字符、控制字符、结尾的点和空格），`engine::round` 和 `download_to` 都先过滤再写；`Dir::list` 跳过符号链接。网页版的库名经 `sanitize`；feat/cloud-sync 的「一键放进文稿」`default_place` 替换掉 `/ \ :` 等字符。
  - **L7 低**：`safe_path` 不拒 Windows 设备名（`CON.md`、`NUL.xml`、`aux.md`），这种文件在 Windows 上写不进去，会让那一轮同步报错而不是跳过。修法：加上设备名检查，和其他坏名字一样列进 `skipped`。
  - **L8 低**：`default_place` 对库名 `..` 不处理（`文稿/..` 就是家目录，非空所以会顺延到 `.. (2)`，不会写错地方，但名字难看）。修法：`.`、`..` 改成 `Quiet`，和 `sanitize` 一致。
  - `Dir::write` 本身不校验路径，安全全靠调用方先过 `safe_path`。建议在 `Dir` 的读、写、删入口再加一道 `debug_assert!(safe_path(path))` 或直接返回错误，免得以后新加的调用路径漏掉（feat/cloud-sync 新增的 `write_batched`、`write_parts`、`settle` 目前也是由 `round` 过滤过的路径调用）。

## 本分支已修（未部署）

改动在 `cloud/api/src/{auth,index}.ts`、`cloud/web/src/index.ts`、`src/cloud/web.rs`；测试在 `cloud/test/security.test.ts`（6 个，在未修的代码上 5 个失败），`cloud/test/web.test.ts` 里依赖 query 协议号的一行改了。`npm test` 42 个全过，`npm run typecheck` 通过。

| # | 改了什么 |
|---|---|
| F1 | `test:` 登录和 `/auth/test` 改成只在 `staging`、`dev` |
| F2 | 协议号只在 WebSocket 升级时可放 query；无 Origin 的读请求，`Sec-Fetch-Site` 是 cross-site / same-site 的拒 |
| F3 | 带 cookie 的 `DELETE /v1/me` 一律 403 |
| F4 | api 所有响应加 nosniff 和 `sandbox` CSP |
| H1/H2 | 网页退出登录、删账号加 `Clear-Site-Data: "cache", "storage"`；客户端退出时另删 `quiet.snap` |

部署 staging 后要手测：网页客户端登录、打开云端文件夹、实时更新（WebSocket）、从客户端和账号页各退出一次，确认再打开是空的开始页（且下次要重新下载 wasm，这是 `"cache"` 的代价）。

## 建议的修复顺序

1. 部署本分支的修复到 staging，手测上面几项。
2. H3 准入名单（D1 一张 `invites` 表或环境变量里的邮箱列表，登录时查；账号页显示「封闭测试」）。
3. H4 会话列表和作废（`GET /v1/sessions`、`DELETE /v1/sessions/:id`、「退出所有设备」，账号页和桌面设置 › 同步各一处）。
4. H5 `history` 改 POST，面板里核对 invocation logs 的内容。
5. H6 先上 WAF 限流规则，再用 Workers Rate Limiting 绑定实现 `auth_per_ip_per_minute`。
6. M1、M2 和低优先级项。

## 第二轮（2026-12-04，本分支，未部署）

用户的决定：H3–H6 和 D1（完整删掉）都修，不部署、不进 main。

| # | 怎么修的 | 测试 |
|---|---|---|
| H5 | `POST /v1/libraries/:id/history {path}`，路径放请求体；`GET …/history?path=` 直接去掉，不留过渡期：已发布的版本没有调用过它（只有本分支前的 feat/cloud-sync 用过），留着只会继续把文件名写进日志。桌面、CLI、网页（经核心的 `Api::history`）一起改。 | `security.test.ts`「logs」；Rust `history_keeps_the_path_out_of_the_address` |
| H6 | `api/src/limiter.ts`：每个 IP 哈希一个小 Durable Object（令牌桶，`auth_per_ip_per_minute` 个/分钟，失败也算），最后一次登录两分钟后自己清空。`/v1/auth/google` 和网页的 `Internal.signIn`（带浏览器的 `CF-Connecting-IP`）都过它；超了 429 `rate_limited` + `Retry-After: 60`，网页开始页一句话说明。`audit.ip_hash` 现在写（加盐 SHA-256 前 32 位）。WAF 规则写在 `cloud/README.md`「Abuse limits at the edge」：两个主机的 `/v1/auth/`、`/auth/`，每 IP 每分钟超 30 次拦 1 分钟（免费计划 10 秒）。 | `security.test.ts`「sign-in per address」3 个 |
| H3 | D1 表 `allowlist`（迁移 0003，邮箱或 `@域名`，小写），新账号注册时查；已有账号不受影响。名单外 403 `closed_beta`，一句固定的话三端一致：网页开始页（锁图标、「换一个 Google 账号」）、桌面 设置 › 云同步 未登录卡片下的提示（中英两套）、`quiet sync login` 的错误。管理：`cloud/scripts/allowlist.sh <staging|prod> list|add|remove`。只有 var `SIGNUP=open` 的环境（dev）跳过。staging 要加 `@example.com` 给测试账号。 | `security.test.ts`「closed beta」3 个；Rust `closed_beta_is_its_own_sign_in_error` |
| H4 | `GET /v1/sessions`（id 是 token 哈希前 16 位，带 kind、设备名、版本、最近使用、`current`），`DELETE /v1/sessions/:id`、`DELETE /v1/sessions`（全部，含当前）。作废时同时关掉这些会话在各库开着的实时通道（WebSocket 打了 `session:` 标签，关闭码 4401）；`/v1/auth/logout` 也走这条。入口：网页账号页「Where you're signed in」每台一个 Sign out、底下 Sign out everywhere（作废到本浏览器时清 cookie + `Clear-Site-Data`）；桌面 设置 › 云同步「登录的设备」每台「退出」、「退出所有设备」；CLI `quiet sync devices`、`devices sign-out ID`、`logout --everywhere`。 | `security.test.ts`「sessions per device」4 个；Rust `sessions_list_and_sign_out` |
| D1 | 网页客户端只在服务端明确说会话无效（401/403）时动手，离线、5xx 不动。浏览器里登录过账号（有打开的云端库或记着用户）时：先离线算出没上传的文件（各库和上次同步状态比，加本浏览器自己的文件夹，指南除外）；没有就直接走退出流程（删 OPFS 整个目录、`quiet.shell`、`quiet.snap`，`POST /auth/sign-out` 带 `Clear-Site-Data` 清缓存和 SW）；有就弹窗「登录已失效」：重新登录（↩，回来后接着上传）/ 下载这些文件（worker 打一个 zip）/ 清除；取消则照旧只读打开，下次打开再问。从没登录过的浏览器保留自己的文件夹。 | `crates/web-sync` `what_would_be_lost_is_known_offline_and_zipped`、`a_stored_zip_has_the_names_and_checksums` |

剩下的风险：弹窗里点「重新登录」却换了另一个账号，`boot` 照旧会丢掉上一个账号的副本（包括没上传的改动）；账号页上删账号的那个浏览器，删除时的 `Clear-Site-Data` 不问没上传的改动（网页客户端 1.5 秒内上传，只有离线写的才会碰上）。

