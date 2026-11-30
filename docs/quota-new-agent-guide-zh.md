# 接入新 agent 的额度与用量

面向给 CC Switch 接入新应用（agent）的贡献者。只讲“用量页能看到它的用量”和“卡片、授权中心、托盘能看到它的额度”这两件事要改哪里；登录流程、供应商表单、配置读写各家不同，不在本文范围。

## 先分清两件事

| | 用量 | 额度 |
| --- | --- | --- |
| 是什么 | 本机会话日志里记的 token 数，CC Switch 按价格表估算费用 | 服务方给的剩余额度（周期窗口、积分、余额） |
| 从哪来 | 会话日志导入器，写进本地数据库 | 实时查服务方接口，结果只放在进程内的额度仓库 |
| 在哪看 | 用量页 | 供应商卡片右侧、授权中心账号行、托盘 |

两者并排展示，不相减。一个应用可以只有其中一样。

## 额度的数据流

```text
供应商卡片 ──┐
授权中心账号行 ┼─► 额度命令（带 trigger）─► quota::refresh ─► 取数函数 ─► 服务方
托盘悬停/面板 ┘                               │
                                             ├─ 先写额度仓库（QuotaStore，按来源键存）
                                             └─ 再发 usage-cache-updated 事件
```

- **来源键**（`services/quota/key.rs` 的 `QuotaSourceKey`）说明一份额度属于谁：`ClientLogin { app }` 是客户端自己的登录，`Account { service, account_id }` 是授权中心的账号，`Provider { app, provider_id }` 是第三方余额或自定义脚本。
- **来源解析**（`services/quota/source.rs` 的 `resolve`）决定一张卡的额度属于哪个键、界面按哪种方式展示（`QuotaDisplay`）。只有后端解析，前端经 `get_provider_quota_sources` 拿结果。
- **刷新入口**（`services/quota/refresh.rs`）决定这一次要不要真的去查：“只手动查询额度”、复用窗口、手动刷新绕过缓存都在这里。额度仓库只有它写。按来源键分派到各服务取数函数的代码在旁边的 `services/quota/fetch.rs`。“只手动查询额度”拦的是查官方账号接口的请求：账号键、客户端登录键一定是；按供应商存的键看来源解析的结果（`QuotaSource::queries_official_api`），所以替一张卡刷新时用 `QuotaSource::request()` 拿请求，不要自己拿键拼。
- **前端登记表**（`src/components/quota/quotaRegistry.tsx` 的 `QUOTA_REGISTRY`）按 `QuotaDisplay.kind` 登记“怎么查、怎么转成额度行、套餐名从哪读”。供应商卡片的额度区、授权中心的额度列、“全部刷新”、副标题里的套餐、事件同步用的缓存键都从它取。

## 用量：应用表一行加一个导入器

1. `src-tauri/src/app_config.rs` 的 `AppType::spec`：新应用那一行把 `session_usage` 写成 `true`。这张表不允许 `_ =>` 分支，每一项都要写。
2. `src-tauri/src/services/session_usage_<应用>.rs`：新建导入器，把会话日志解析成请求记录。照现有的写，例如 `session_usage_kimi.rs`。
3. `src-tauri/src/services/session_usage.rs` 的 `session_importer`：加一条 `AppType::X => ("_x_session", 导入函数)`。占位供应商名不能和别的应用重复。
4. `src/config/appSpecs.ts` 的 `APP_SPECS`：同一行把 `sessionUsage` 写成 `true`。
5. 重新生成两边比对用的夹具：`CC_SWITCH_UPDATE_GOLDEN=1 cargo test app_specs_match_shared_fixture`，提交 `tests/config/appSpecs.json`。

导入调度、统计里的来源标签、用量页的应用筛选、请求日志里的显示名都从这两张表派生，不用再改清单。

## 额度：先判断走哪条路

| 情况 | 走哪条 | 要写展示代码吗 |
| --- | --- | --- |
| 额度是客户端自己登录的那个号的，数据能归一成 `SubscriptionQuota` | 捷径一 | 不用，前端一行不改 |
| 额度按授权中心的账号查，数据能归一成 `SubscriptionQuota` | 捷径二 | 不用，登记表加一条 |
| 数据装不进 `SubscriptionQuota`（如积分加到期明细） | 特殊形状 | 多写一个转行函数 |
| 第三方中转站的余额、套餐 | 不属于本文 | 用现有的用量脚本模板 |

`SubscriptionQuota`（`src-tauri/src/services/subscription.rs`，前端 `src/types/subscription.ts`）能装：若干周期窗口（`tiers`，每档有名字、已用百分比、重置时间）、套餐名、Credits 余额、存下的重置次数、额外用量。大多数订阅制服务都装得下，先试着归一。

### 捷径一：客户端自己的登录

官方卡没绑授权中心账号、跟着 CLI 当前登录的情况。来源键是 `ClientLogin { app }`，展示方式是现成的 `clientLogin`。

| 文件 | 改什么 |
| --- | --- |
| `src-tauri/src/app_config.rs` | `AppType::spec` 里 `official_subscription: true` |
| `src-tauri/src/services/subscription.rs` | `get_subscription_quota` 加一条：读这个客户端的凭据、调服务方接口、返回 `SubscriptionQuota` |
| `src/config/appSpecs.ts` | `officialSubscription: true` |
| `tests/config/appSpecs.json` | 用上面的命令重新生成 |

取数函数里注意：

- 没登录返回 `SubscriptionQuota::not_found(...)`，界面和托盘都不显示。
- 登录过期、令牌待刷新用对应的 `CredentialStatus`；上游 5xx、429 标成 `QuotaFailureKind::Transient`（`services/quota/failure.rs` 的 `from_http_status`）。失败类别由取数处给出，前端不匹配错误文案。
- 没有结果可给、只能返回 `Err` 时，错误类型是 `QuotaFetchError`（同在 `failure.rs`），也要带类别：只有传输层错误（连不上、超时、读响应体中断）用 `QuotaFetchError::transient`；没有账号、读不到登录用 `no_credentials`（托盘不显示）；上游拒了凭据用 `login_expired`；其余用 `config`。`String` 不会自动转成 `QuotaFetchError`，每个报错点都要用 `map_err` 明说类别。刷新入口只把瞬时的报错原样以 `Err` 交给界面（界面保留上一次的结果）；其余类别的报错换成带类别的失败结果返回，和取到一份失败结果一样写仓库、发事件。
- 档名用现有的（`five_hour`、`seven_day`、`monthly` 等）就不用加文案。用了新档名要在 `src/components/quota/subscriptionQuotaLines.ts` 的 `TIER_I18N_KEYS` 登记，并在 8 个语言文件里各加 `subscription.<档名>` 和 `subscription.short.<档名>`；没登记的档名不显示。

来源解析不用改：`resolve` 对开了官方订阅额度的官方卡已经返回 `ClientLogin`。应用在 `TRAY_APPS` 里的话托盘也直接可用。

### 捷径二：授权中心的账号

一个应用有多个托管账号、每张卡绑其中一个的情况。来源键是 `Account { service, account_id }`，需要新的账号服务和展示种类。

后端：

| 文件 | 改什么 |
| --- | --- |
| `src-tauri/src/services/quota/key.rs` | `QuotaAccountService` 加一个变体；`shape()` 里归到 `QuotaShape::Subscription` |
| 取数函数所在的服务文件 | 按账号 id 查，返回 `SubscriptionQuota`（注意事项同捷径一） |
| `src-tauri/src/services/quota/fetch.rs` | `fetch` 加一条分派 |
| `src-tauri/src/services/quota/refresh.rs` | `interactive_max_age` 给出自动查询的复用窗口（一般是零，每次都查；取数很慢的才给窗口） |
| `src-tauri/src/services/quota/source.rs` | `QuotaDisplay` 加一个变体；`resolve` 加一条规则：什么样的卡属于这种账号、默认查不查、绑定的账号 id 是什么。同文件的测试表补上这种卡 |
| `src-tauri/src/frontend_parity_tests.rs` | `quota_enums` 里的账号服务、展示方式列表各加一项（不加编译不过）；`quota_sources::cards()` 加一张这种卡。然后重新生成两份夹具：`CC_SWITCH_UPDATE_GOLDEN=1 cargo test backend_constants_match_shared_fixture` 和 `CC_SWITCH_UPDATE_GOLDEN=1 cargo test quota_sources_match_shared_fixture`，提交 `tests/config/backendConstants.json`、`tests/config/quotaSources.json` |
| `src-tauri/src/commands/` 下这个应用的命令文件 | 加额度命令：`trigger: QuotaTrigger` 是必填参数；拼出账号键（`QuotaSourceKey::account` 自己去掉账号 id 首尾的空白），调 `quota::refresh_interactive(&app, key, trigger)`，把结果 `into_subscription()` 返回。照 `commands/kimi_oauth.rs` 的 `kimi_oauth_quota` |
| `src-tauri/src/lib.rs` | 在 `invoke_handler` 里注册这个命令 |
| `src-tauri/src/services/quota/mod.rs` | 测试里的 `QUOTA_FETCH_COMMANDS` 加上这个命令名；前端 `tests/lib/quotaPolicyBoundary.test.ts` 的 `QUOTA_FETCH_COMMANDS` 同样加上 |
| 删除账号、登出的路径 | 走授权中心通用命令的，在 `commands/auth.rs` 的 `QUOTA_SERVICES` 表加一行；自己有删除命令的，成功后调 `quota::forget_account`，并在同文件测试的 `removed_through_auth_center` 里写明。否则删掉的账号在仓库里还留着快照 |

前端：

| 文件 | 改什么 |
| --- | --- |
| `src/lib/api/subscription.ts` | `QUOTA_ACCOUNT_SERVICES` 数组、`QuotaDisplay` 类型和它下面的 `QUOTA_DISPLAY_KIND_TABLE` 各加一项（顺序照后端的）；加命令封装（带 `trigger` 参数） |
| `src/lib/query/subscription.ts` | 加查询 hook，用 `useQuotaQuery` 发请求（不要直接用 `useQuery`，否则“只手动查询额度”管不到它） |
| `src/components/quota/quotaRegistry.tsx` | `QUOTA_REGISTRY` 加一条，`ACCOUNT_QUOTA_KIND` 加一行映射 |
| 授权中心这个应用的账号区 | 账号行的额度列写 `<AccountQuota service="..." accountId={...} login={...} />`，套餐用 `useAccountQuotaPlans("...", ids)` |

登记表的一条长这样（Claude 官方账号的写法）：

```tsx
claudeAccount: withAccount("claudeAccount", {
  // 卡片上的查询：正在用的那张卡按后端给的间隔自动刷新
  useCardQuota: (args) => {
    const { autoQuery, autoQueryIntervalMinutes } = autoQueryOptions(args);
    return quotaState(
      useClaudeAccountQuota(args.display.accountId, {
        autoQuery,
        autoQueryIntervalMinutes,
      }),
    );
  },
  // 转行函数用现成的；expiredHintTool 是登录过期时提示用户运行的 CLI 命令名
  toView: (ctx, quota: SubscriptionQuota) =>
    subscriptionQuotaView(ctx, quota, { expiredHintTool: "claude" }),
  // 授权中心账号行：查询键前缀要和 hook 里的 queryKey 一致，账号 id 紧跟其后
  account: {
    keyPrefix: ["claude_official", "quota"],
    useQuota: accountQuery(useClaudeAccountQuota),
  },
}),
```

可选的几项：

- `cardPlanKey`：卡片副标题末尾要跟套餐名时给出，返回卡片额度查询的缓存键。
- `pickPlan`：套餐名不在 `planName` 字段时给出。
- `account.defaultAccountOf`：没绑账号的卡用 `"default"` 当账号 id、跟着授权中心默认账号走时给出。
- `account.useInactiveQuota`、`account.refreshable`：只有当前登录的账号才能实时查的服务用（见 Antigravity 那一条）。

不用碰：`ProviderCard.tsx`、`AccountQuota.tsx`、`RefreshAllQuotaButton.tsx`、`useUsageCacheBridge.ts`、额度仓库、失败分类、任何展示组件。

### 特殊形状：数据装不进 SubscriptionQuota

参考 CodeBuddy、WorkBuddy（积分加到期明细）和 Copilot（三项额度各带次数）。在捷径二的基础上多做这些：

| 文件 | 改什么 |
| --- | --- |
| `src-tauri/src/services/quota/store.rs` | `QuotaRaw`、`QuotaShape` 各加一个变体，补上 `From`、`absent`、`failure`、`stamped` 等几处 `match` |
| `src-tauri/src/services/quota/failure.rs` | `classify` 加一条：这种结果怎么算失败、归哪一类 |
| `src-tauri/src/services/quota/refresh.rs` | `shape_name` 加一条 |
| `src/lib/api/subscription.ts` | `QUOTA_SHAPES` 加一项（后端 `frontend_parity_tests.rs` 的 `quota_enums::shapes` 同步加，重新生成 `backendConstants.json`） |
| `src/hooks/useUsageCacheBridge.ts` | 事件负载的类型加一项。不进托盘的应用只有界面自己的查询会写它的键，结果已随命令返回，不用同步 |
| `src/components/quota/quotaViews.tsx` | 写一个转行函数 `(ctx, data) => QuotaView`，登记表条目的 `toView` 用它 |

转行函数的输出是 `QuotaView`（`src/components/quota/quotaView.ts`）：

- `rows`：若干 `{ label, line }`，`line` 是 `QuotaLine`（`quotaRules.ts`）。条的长度、颜色、数值、悬停说明、重置时间、可点开的明细都在 `QuotaLine` 里表达，不用写组件。
- `failed`：写“额度查询失败”加原因。
- `note`：查成功但没有额度时的一句灰字。
- `null`：不显示。

`ctx.surface` 说明画在哪：`card` 是卡片右侧（最多两行，没有档名一列，需要的话把标签并进 `line.text`），`account` 是授权中心账号行（档名单独一列）。同一份数据在两处的差别都写在转行函数里，例如 Copilot 在卡片上略去计划不含的项。

只有交互和通用额度区差得很远时才登记成自定义渲染（`custom(...)` 加 `renderCard`）。现在只有两条：Copilot CLI 官方卡要先定下查哪个账号，定不下来时刷新的是 CLI 登录而不是额度；第三方脚本额度的结果是 `UsageResult`，有自己的模板和多套餐展开。

## 托盘

托盘只列 `src-tauri/src/tray.rs` 里 `TRAY_APPS` 的应用，是产品范围。新应用不进托盘就不用改。

要进托盘时：把应用加进 `TRAY_APPS`；托盘只画订阅额度和脚本结果两种形状，归一成 `SubscriptionQuota` 的直接可用；需要新文案的硬编码在 `tray.rs` 的 `TrayTexts`，每种语言都要写。特殊形状没有托盘消费者，不要为它在 Rust 里加转行函数。

## 语言文件

新增的用户可见文案要同步 `src/i18n/locales/` 下全部 8 个文件（`zh`、`zh-TW`、`en`、`ja`、`ko`、`de`、`ru`、`tr`）。JSX 里不直接写中文。

## 必须保持的行为

- 绑了账号的卡读不到自己的键时，不回退到客户端登录或脚本的键。
- 关闭额度查询、删除卡片、删除账号、登出后，对应快照要清掉。卡片这一侧由 `quota::forget_unused` 处理，账号这一侧见捷径二表格最后一行。
- 开了“只手动查询额度”时不自动查官方账号额度，已有结果照常显示；第三方余额和脚本不受影响。这由 `useQuotaQuery` 和刷新入口保证，hook 里不要自己读这个设置。供应商卡片的脚本额度（`useUsageQuery`）前端不拦、只带 `trigger`，卡上存着官方模板时由后端拦下；没有快照可给时命令返回 `null`，卡片显示“点刷新查询额度”。
- 用户隐藏的应用不发起额度查询。
- 未登录、读不到凭据时不显示额度；登录过期和令牌待刷新分别提示。

## 会被哪些测试拦住

| 测试 | 拦什么 |
| --- | --- |
| `AppType::spec` 没有 `_ =>` 分支（编译期） | 新应用漏写功能表的某一项 |
| `session_usage::tests::session_importers_match_app_specs` | 应用表说有用量却没登记导入器，或反过来；占位供应商名重复 |
| `app_config` 的 `app_specs_match_shared_fixture`、`tests/config/appSpecs.test.ts` | 前后端两张应用表不一致 |
| `quota::tests::quota_snapshots_stay_in_quota_store` | 在额度模块之外自己攒一份额度缓存 |
| `quota::tests::quota_is_written_only_through_refresh` | 绕过刷新入口直接写额度仓库 |
| `quota::tests::quota_source_is_resolved_only_here` | 在别处按用量开关、模板、绑定账号自己判断额度来源 |
| `quota::failure` 的测试 | 把 5xx 当成登录过期，或把没标成功的结果当成成功 |
| `frontend_parity_tests` 的 `backend_constants_match_shared_fixture`、`tests/config/backendConstants.test.ts` | 后端的展示方式、账号服务、失败类别、结果形状和前端手抄的取值不一致 |
| `frontend_parity_tests` 的 `quota_sources_match_shared_fixture` | 来源解析的规则变了（夹具卡片解析出的来源和提交的 `quotaSources.json` 不同）；前端卡片测试的来源取自这份夹具 |
| `quotaRegistry.tsx` 的 `satisfies`（typecheck） | 后端加了展示种类或账号服务，前端登记表没加 |
| `tests/components/quotaRegistry.test.tsx` | 登记表声明的缓存键和查询 hook 实际用的不一致；账号行画不出来 |
| `tests/components/ProviderCard.quotaSource.test.tsx` | `ProviderCard.tsx` 里重新出现来源判断或按服务引入额度组件 |
| `quota::tests::registered_quota_commands_fetch_through_refresh` | 注册了名字带 quota / usage / balance 的命令却没表态；名单里的额度命令函数体不调刷新入口 |
| `commands::auth` 的 `auth_providers_and_quota_account_services_map_one_to_one` | 加了账号服务，却没说明它的账号删除、登出时在哪里清快照 |
| `tests/lib/quotaPolicyBoundary.test.ts` | 前端别处读“只手动查询额度”设置，或自己加复用窗口、强制刷新旁路；查询 hook 里不经 `useQuotaQuery` 直接调额度命令；`src/lib/api/` 里新加的额度封装没进额度命令名单，或没把 `trigger` 传给后端 |
| `tests/lib/registeredCommands.test.ts` | 注册了没有前端调用方的命令，或前端调了没注册的命令 |
| `tests/config/localeParity.test.ts` | 语言文件的键不齐；JSX 里直接写了中文 |

新增展示种类后记得在 `tests/components/quotaRegistry.test.tsx` 的用例表里补上它（种类和账号服务的清单取自 `backendConstants.json`，不用手写），并给 `source.rs` 的规则测试表加用例。前端卡片测试要画这种卡时，来源用 `tests/utils/quotaSource.ts` 的 `resolvedQuotaSource(appId, provider)` 从 `quotaSources.json` 取，不要在测试里模仿后端的规则。

## 提交前检查

CI 固定 Rust 1.95：

```bash
cd src-tauri
cargo +1.95 fmt --check
cargo +1.95 clippy --all-targets -- -D warnings
cargo +1.95 nextest run
cd ..
pnpm typecheck
pnpm format:check
pnpm exec vitest run
pnpm knip
```

排查“托盘和主窗口显示的额度不一样”“这张卡为什么不查额度”：设置 → 数据 → 应用诊断日志 → “复制额度诊断信息”，得到“只手动查询额度”开没开、额度仓库里每个键的形状、成败、现在还展不展示、时间戳和失败类别，以及界面上显示着的各应用下每张卡解析到的来源（键、展示种类、是不是官方接口；账号与供应商 id 已打码）。日志级别调到 debug 时，刷新入口每次的决定（被策略拦下、复用快照、取了数、报错及类别）各记一行 `[Quota]`。
