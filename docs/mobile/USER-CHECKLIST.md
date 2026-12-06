# iOS 正式版：只能用户做的事

代码和打包都已经备好（`packaging/ios/`），下面这些需要用账号、证书或密钥，只能你来做。按顺序做下来就能交 App Store 审核。每项写了去哪个页面、填什么、跑哪条命令。

团队 ID：`9UXM7M6CX5`；Bundle ID：`com.s1dashu.quietmd`。

## 1. Apple Developer（developer.apple.com › Account）

1. **App ID 打开 Sign in with Apple**：Certificates, Identifiers & Profiles › Identifiers › `com.s1dashu.quietmd`（没有就点 + 新建，类型 App IDs › App，Bundle ID 选 Explicit，填 `com.s1dashu.quietmd`）› Capabilities 勾上 **Sign in with Apple**（Enable as a primary App ID）› Save。
2. **Sign in with Apple 的 .p8（上架前必须配，否则删号时不会撤销 Apple 授权）**：Keys › + › 名字填 `Quiet Sign in with Apple`，勾 **Sign in with Apple** › Configure 选 App ID `com.s1dashu.quietmd` › Continue › Register › **Download** 那个 `AuthKey_<KeyID>.p8`（只能下载一次）。记下 Key ID 和团队 ID（`9UXM7M6CX5`）。然后在仓库的 `cloud/` 目录下各跑一次（密钥只在你的终端里输入，不进仓库）：
   ```bash
   npx wrangler secret put APPLE_P8 -c api/wrangler.jsonc --env prod < AuthKey_XXXX.p8
   ```
   ```bash
   npx wrangler secret put APPLE_KEY_ID -c api/wrangler.jsonc --env prod
   ```
   ```bash
   npx wrangler secret put APPLE_TEAM_ID -c api/wrangler.jsonc --env prod
   ```
   staging 把三条里的 `--env prod` 换成 `--env staging` 再跑一遍。
3. **Services ID**：只有网页端也要用 Apple 登录时才需要（Identifiers › + › Services IDs，例如 `md.quiet.signin`，勾 Sign in with Apple，Configure 里 Domains 填 `quiet.md`、`api.quiet.md`，Return URL 填服务端给的回调地址）。iOS App 本身不需要它，可以先不建。
4. **证书和描述文件**：不用手建。Xcode › Settings › Accounts 登录团队账号后，`archive.sh` 用自动签名（`-allowProvisioningUpdates`）会自己建 Apple Distribution 证书和 App Store 描述文件。

## 2. App Store Connect（appstoreconnect.apple.com）

1. **新建 App**：My Apps › + › New App：平台 iOS；名字 `Quiet`（被占用就用 `Quiet Notes` 之类，名字只影响商店显示）；主要语言 简体中文 或 English；Bundle ID 选 `com.s1dashu.quietmd`；SKU 随便填（如 `quiet-ios`）；User Access 选 Full Access。
2. **App 信息**：类别 生产力工具（Productivity），次要类别 工具；内容版权：不含第三方内容。
3. **年龄分级**：问卷全部选「无」，结果是 4+。
4. **隐私政策网址**：`https://quiet.md/privacy`（若网站还没有这个页面，先让网页会话补一页）。支持网址：`https://quiet.md` 或 GitHub issues 地址。
5. **App 隐私问卷**（App Privacy › Get Started）：收集数据 选「是」，勾 **联系信息 › 电子邮件地址**、**联系信息 › 姓名**、**标识符 › 用户 ID**、**用户内容 › 其他用户内容**；每一项都选：用途「App 功能」，「与用户身份关联」是，「用于追踪」否。和 App 里的 PrivacyInfo.xcprivacy 一致。
6. **账号删除**：审核备注里写一句「设置 › 同步 › 注销账号 可在 App 内删除账号」。
7. ~~审核用演示账号~~ **不需要**：Sign-in required 照勾，Notes 写「用 Sign in with Apple 登录即可，不需要测试账号」（见 RELEASE-DECISIONS.md）。
8. ~~送审期间的封闭测试白名单~~ **已定（2026-12-04）**：prod 白名单已放行 `@privaterelay.appleid.com`。**审核通过后必须撤掉**：`cloud/scripts/allowlist.sh prod remove @privaterelay.appleid.com`。眼下只上 TestFlight 内部测试，用不到这条。
9. **截图**：至少 6.9 寸 iPhone（1320×2868 或 1290×2796）和 13 寸 iPad（2064×2752）各 1–10 张。可以明天定稿 UI 后用真机截（侧键+音量上）或让会话用 Mac mini 离屏出图。
10. **版本说明、描述、关键词、推广文本**：可以让会话起草，你审。

## 3. Google Cloud（console.cloud.google.com › APIs & Services › Credentials）

1. ~~项目选 **quiet-516421**，建 iOS 客户端（Bundle ID `com.s1dashu.quietmd`，Team `9UXM7M6CX5`）~~ **已代办（2026-12-04）**：Client ID `314653000605-4ijodbfel0tjmga3ah1j404aakcdbnff.apps.googleusercontent.com`。
2. ~~填进 `packaging/ios/Config/Base.xcconfig` 的 `GOOGLE_IOS_CLIENT_ID`~~ **已填**；回调 scheme 是它的反转 `com.googleusercontent.apps.314653000605-4ijodbfel0tjmga3ah1j404aakcdbnff`，由登录弹窗（ASWebAuthenticationSession）接住，不用另注册 URL Type。
3. ~~把 Client ID 加进服务端 `GOOGLE_CLIENT_IDS`~~ 网页会话在加；加好之前真机上 Google 登录会被服务端拒收。
4. **你本人在真机上点一次 Google 登录**确认能进（会话不代点）。
5. OAuth consent screen 若还在 Testing 状态，要 Publish App 改成 In production，否则只有测试用户能登录。

## 4. 服务端（网页会话做，需要你提供密钥）

- `POST /v1/auth/apple` 已上 staging 和 prod（feat/cloud-web-client b8c700d8）：aud = `com.s1dashu.quietmd`，nonce = sha256hex(原文)。
- 删号撤销 Apple 授权：等第 1 节第 2 步的三个 secret 配好就生效。
- `GOOGLE_CLIENT_IDS` 加上 iOS 客户端 ID（第 3 节第 3 步，网页会话在做）。

## 5. 出包和上传（你的 Mac，Xcode 已登录团队账号）

```bash
packaging/ios/archive.sh
```

```bash
EXPORT=1 UPLOAD=1 packaging/ios/archive.sh
```

第一条只出 `dist/ios-<版本>/Quiet-<版本>-<build>.xcarchive`，可以在 Xcode › Window › Organizer 里看到，也可以从那里 Distribute App › App Store Connect › Upload。第二条直接导出并上传。上传后在 App Store Connect › TestFlight 里等处理完（10–30 分钟），先装 TestFlight 自测，再在 App Store 页签选这个 build 提交审核。

## 6. 真机上要你亲手试的（会话不能替你点）

- Google 登录（iOS 客户端建好、服务端加好 ID 之后）。
- Sign in with Apple（App ID 打开能力、服务端接口上线之后；开发描述文件是通配符的，要用 archive 出的 TestFlight 包试）。
- 设置 › 同步 › 注销账号：用一个测试账号走完，确认服务端账号和云端数据删除、Apple 授权被撤销。
