# 接入新 agent 的额度与用量

面向给 CC Switch 接入新应用（agent）的贡献者。只讲“用量页能看到它的用量”和“卡片、授权中心、托盘能看到它的额度”这两件事要改哪里；登录流程、供应商表单、配置读写各家不同，不在本文范围。

每张文件清单的最后一列写明这一项漏了会怎样：

- **编译器**：`cargo` 或 `pnpm typecheck` 过不了。
- **测试名**：能过编译，但这条测试会失败。
- **没人拦**：编译和测试都过，功能静默缺一块，只能靠人记得。这类项集中列在各节末尾。

## 先分清两件事

| | 用量 | 额度 |
| --- | --- | --- |
| 是什么 | 本机会话日志里记的 token 数，CC Switch 按价格表估算费用 | 服务方给的剩余额度（周期窗口、积分、余额） |
| 从哪来 | 会话日志导入器，写进本地数据库 | 实时查服务方接口，结果只放在进程内的额度仓库 |
| 在哪看 | 用量页 | 供应商卡片右侧、授权中心账号行、托盘 |

两者并排展示，不相减。一个应用可以只有其中一样。

## 额度的数据流

```text
供应商卡片 ───┐  额度命令（每条都带 trigger: auto | manual）
授权中心账号行 ┼─────────────────────────────┐
用量弹窗「测试」┘                              ▼
托盘悬停 / 托盘面板 ── quota::refresh(Auto) ─► 刷新入口 refresh.rs ─► fetch.rs 按来源键分派 ─► 服务方
                                              │   ① 只手动查询额度：自动触发的官方接口请求不取数
                                              │   ② 时效：快照比 max_age 新就直接给它
                                              │
                                              ├─ 先写额度仓库 QuotaStore（按来源键存，记失败类别）
                                              ├─ 再发 usage-cache-updated 事件 ─► useUsageCacheBridge ─► 界面的查询缓存
                                              └─ 再合并刷新托盘
```

- **来源键**（`src-tauri/src/services/quota/key.rs` 的 `QuotaSourceKey`）说明一份额度属于谁：`ClientLogin { app }` 是客户端自己的登录，`Account { service, account_id }` 是授权中心的账号，`Provider { app, provider_id }` 是第三方余额或自定义脚本。每个键下只存一种形状（`QuotaSourceKey::shape`）。
- **卡片身份**（`src-tauri/src/provider_identity.rs` 的 `identify`）回答“这张卡是谁的”：是不是官方卡（`official`）、界面按哪种卡画（`CardKind`）、用授权中心的哪个账号（`CardAccount`：哪个服务、账号 id、是卡上绑的还是跟默认账号 / 客户端登录、定不出时的原因）、有没有“配置用量查询”入口、没存过开关时默认查不查、用量配置弹窗给哪些模板（`CardUsage`）。只有这一处判断，Copilot 卡也只在这里认（`copilot_evidence`）。`kind` / `account` 说的是副标题写谁；Copilot 反代卡恒查 Copilot 额度是另算的（`copilot_proxy_account`）：类型已经改成别的、用量模板还留着 Copilot 的旧卡，副标题写它实际用的账号，额度仍是 GitHub 账号的。
- **来源解析**（`services/quota/source.rs` 的 `resolve`）在那份身份之上加用量开关、模板和间隔，决定一张卡的额度属于哪个键、界面按哪种方式展示（`QuotaDisplay`，绑定的账号在里面）、多久定时重查一次（`QuotaSource.auto_query_minutes`，每种卡都是具体数值，界面不另设默认）。身份说是哪个账号，来源就按哪个账号，不各算各的。
- **下发**：`get_provider_cards` 命令把供应商列表连同每张卡的身份、额度来源、弹窗“测试”查的来源（`quotaTestSource`）一次返回。前端的列表查询（`src/lib/query/queries.ts` 的 `providersQueryOptions`）把它们存成一条缓存，卡片用 `useProviderCardInfo`（`src/lib/query/quotaSource.ts`）读：卡片渲染时身份和列表总是同时可用。卡片副标题、用量配置入口、用量配置弹窗、托盘账号标签都读这份身份，不读卡上的 `meta` / `settingsConfig` / `category` 自己判断。
- **刷新入口**（`services/quota/refresh.rs` 的 `refresh` / `refresh_interactive`）决定这一次要不要真的去查：“只手动查询额度”、复用窗口、手动刷新绕过缓存都在这里。额度仓库只有它写。所有额度命令都带必填的 `trigger: QuotaTrigger` 参数并调它，没有例外。按来源键分派到各服务取数函数的代码在旁边的 `services/quota/fetch.rs`。“只手动查询额度”拦的是查官方账号接口的请求：账号键、客户端登录键一定是；按供应商存的键看来源解析的结果（`QuotaSource::queries_official_api`），所以替一张卡刷新时用 `QuotaSource::request()` 拿请求，不要自己拿键拼。
- **Antigravity 的失败按登录记**（`services/quota/fetch.rs` 的 `AgyLiveFailures`）：起 agy 的实时查询没查到（超时、请先登录、没返回额度）时，另记一份“替哪份登录、什么时候、什么结果”。客户端登录的键和当前登录那个号的账号键问的是同一次 `/usage`，20 秒内其中一个再被问到（含排在同一把锁后面的）直接拿这份结果，不再起一次 agy；仓库里这两个键下记着的失败也只在它还是替现在这份登录记的时候复用——登录完成、收录、切号、登出之后下一次就真的去查（`QuotaRequest::cached_failures_stale`）。登录换没换看 `AgyAccountManager::try_current_login` 给的账号和记号，没收录的登录也认得出。
- **失败类别**（`services/quota/failure.rs` 的 `QuotaFailureKind`）由取数处给出，仓库条目上记着（`QuotaEntry::failure`）。界面和托盘只读类别，不匹配报错文案。瞬时失败后上一次成功的结果还展示 `KEEP_LAST_GOOD_MS`（后端 `failure.rs`、前端 `src/lib/query/queries.ts` 各一份，值经 `backendConstants.json` 比对）。
- **展示模型**（`services/quota/view.rs` 的 `QuotaPresentation`）把仓库里的一条快照解释成“要画什么”，不带文案：每一行是什么（哪一组的哪一档、余额、Copilot 的哪一项、积分……）、数值（百分比 / 余额 / 只有已用 / 不限量 / 不含 / 过期，各是一种，不用特殊的浮点数表示）、重置时间、是不是快用完，加上套餐名、失败类别、查询时间、画的是不是上一次的结果。五种原始结果怎么读只在这里写一遍；托盘菜单和托盘面板拿它写成当前语言的文字。详见下面“展示模型”一节。
- **落盘的上一次结果**：仓库只在内存里。Antigravity、WorkBuddy 只有当前登着的号能实时查，切走的号要一直显示切走前查到的，所以这两种账号的账号表里各存着每个号最后一次查到的额度。那份只是备份：取数成功时写一次（`AgyAccountManager::record_quota`、WorkBuddy 的 `save_quota`），仓库里没有这个键的数据时由 `quota::last_known` 经 `fetch.rs` 的 `load_persisted` 读回来、装进仓库（带着“现在查不了”的类别，从不算新，下一次刷新照常去查）。命令、托盘、取数函数要“这个号上一次的额度”都问 `quota::last_known` 或直接读仓库，不读账号表。
- **前端登记表**（`src/components/quota/quotaRegistry.tsx` 的 `QUOTA_REGISTRY`）按 `QuotaDisplay.kind` 登记“怎么查、怎么转成额度行、套餐名从哪读”。供应商卡片的额度区、授权中心的额度列、“全部刷新”、副标题里的套餐、事件同步用的缓存键都从它取。
- **事件同步**（`src/hooks/useUsageCacheBridge.ts`）把后端写仓库后的通知按来源键写进界面的查询缓存：托盘查到的卡片立刻看得到，反过来卡片查到的结果写了仓库、托盘也跟着更新。

## 用量：应用表一行加一个导入器

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/app_config.rs` | `AppType::spec` 新应用那一行把 `session_usage` 写成 `true`。这张表没有 `_ =>` 分支 | 编译器（漏写整行）；写成 `false` 时 `session_importers_match_app_specs` |
| `src-tauri/src/services/session_usage_<应用>.rs` | 新建导入器，把会话日志解析成请求记录。照现有的写，例如 `session_usage_kimi.rs` | 下一行引用它，编译器 |
| `src-tauri/src/services/session_usage.rs` | `session_importer` 加一条 `AppType::X => ("_x_session", 导入函数)`。占位供应商名不能和别的应用重复 | `session_usage::tests::session_importers_match_app_specs` |
| `src/config/appSpecs.ts` | `APP_SPECS` 同一行把 `sessionUsage` 写成 `true` | `tests/config/appSpecs.test.ts` |
| `tests/config/appSpecs.json` | 重新生成：`CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test app_specs_match_shared_fixture` | `app_config` 的 `app_specs_match_shared_fixture` |

导入调度、统计里的来源标签、用量页的应用筛选、请求日志里的显示名都从这两张表派生，不用再改清单。

同一个应用还有第二处本地数据（CodeBuddy 的 IDE 插件和 CLI 分开存）时不另占一行应用：再写一个导入器（`session_usage_codebuddy_ide.rs`），在 `session_importer` 开头的 `extra` 里给这个应用加一条 `(步骤名, 导入函数)`。它的记录写同一个 `app_type` 和占位供应商名，只是 `data_source` 不同；步骤名只出现在同步失败的报错里。

## 额度：先判断走哪条路

| 情况 | 走哪条 | 要写展示代码吗 |
| --- | --- | --- |
| 额度是客户端自己登录的那个号的，数据能归一成 `SubscriptionQuota` | 捷径一 | 不用，前端一行不改 |
| 额度按授权中心的账号查，数据能归一成 `SubscriptionQuota` | 捷径二 | 不用，登记表加一条 |
| 数据装不进 `SubscriptionQuota`（积分加到期明细、几项额度各带次数） | 特殊形状 | 多写一个转行函数 |
| 第三方中转站的余额、套餐 | 不属于本文 | 用现有的用量脚本模板 |

`SubscriptionQuota`（`src-tauri/src/services/subscription.rs`，前端 `src/types/subscription.ts`）能装：若干周期窗口（`tiers`，每档有名字、已用百分比、重置时间）、套餐名、Credits 余额、存下的重置次数、额外用量。大多数订阅制服务都装得下，先试着归一。

### 取数函数的共同约定

三条路的取数函数都按这几条写：

- 没登录返回 `SubscriptionQuota::not_found(...)`，界面和托盘都不显示。
- 登录过期、令牌待刷新用对应的 `CredentialStatus`；上游非 2xx 用 `SubscriptionQuota::with_http_status`（5xx、429、408 归瞬时，其余归配置错误，见 `QuotaFailureKind::from_http_status`）。
- 没有结果可给、只能返回 `Err` 时，错误类型是 `QuotaFetchError`（`failure.rs`），也要带类别：只有传输层错误（连不上、超时、读响应体中断）用 `QuotaFetchError::transient`；没有账号、读不到登录用 `no_credentials`（托盘不显示）；上游拒了凭据用 `login_expired`；其余用 `config`。`String` 不会自动转成 `QuotaFetchError`，每个报错点都要用 `map_err` 明说类别（漏了编译不过）。刷新入口只把瞬时的报错原样以 `Err` 交给界面（界面保留上一次的结果）；其余类别的报错换成带类别的失败结果返回，和取到一份失败结果一样写仓库、发事件。
- 档名用现有的（`five_hour`、`seven_day`、`monthly` 等）就不用加文案。用了新档名要在 `src/components/quota/subscriptionQuotaLines.ts` 的 `TIER_I18N_KEYS` 登记，并在 8 个语言文件里各加 `subscription.<档名>` 和 `subscription.short.<档名>`。**没登记的档名不显示，没人拦。**

### 捷径一：客户端自己的登录

官方卡没绑授权中心账号、跟着 CLI 当前登录的情况。来源键是 `ClientLogin { app }`，展示方式是现成的 `clientLogin`。

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/app_config.rs` | `AppType::spec` 里 `official_subscription: true` | 这一项不写就没有这个功能 |
| `src-tauri/src/services/subscription.rs` | `SubscriptionClient` 加一个成员，`SubscriptionClient::of` 加一条 `"<应用 id>" => Some(...)`，`get_subscription_quota` 的 `match` 加这个成员的取数（读这个客户端的凭据、调服务方接口、返回 `SubscriptionQuota`） | 没加成员：`subscription::tests::every_official_subscription_app_has_a_fetcher`；加了成员没写取数：编译器（`match` 没有 `_ =>`） |
| `src/config/appSpecs.ts` | `officialSubscription: true` | `tests/config/appSpecs.test.ts` |
| `tests/config/appSpecs.json` | 用上面的命令重新生成 | `app_specs_match_shared_fixture` |

身份和来源解析都不用改：`identify` 对官方卡给出 `official: true`、用量模板 `officialSubscription`，`resolve` 对开了官方订阅额度的官方卡返回 `ClientLogin`。卡片上的“配置用量查询”入口、用量配置弹窗里的“官方订阅额度”模板和“测试”（查客户端登录）都跟着身份走，前端不用改。托盘列出全部应用，切换式应用（`AppSpec.additive` 为 `false`）在用的那张卡的额度托盘直接可用。

没人拦、要自己记得的两处：

- **什么算官方卡。** `provider_identity.rs` 的 `is_official_card` 对新应用只认 `category == "official"`（最后的 `_ => false`）；按配置认（没有自定义地址 / API Key 就算官方）的只有 Claude、Codex、Gemini、Antigravity、Copilot CLI、Kimi。新应用的官方卡必须由预设或保存逻辑写上 `category: "official"`，否则身份里 `official` 是 `false`，`resolve` 走不到 `ClientLogin`，额度静默不显示、弹窗里也没有官方订阅模板。要给新应用加按配置认的规则，只改 `is_official_card` 一处（前端没有对应的判断），在同目录 `provider_identity/tests.rs` 的表里补用例，并在 `frontend_parity_tests.rs` 的 `quota_sources::cards()` 里补两张卡（是 / 不是各一张）后重新生成夹具。
- **过期提示里的 CLI 名。** 登录过期时界面提示“请运行 `<命令>` 重新登录”，命令名默认就是 appId（`quotaRegistry.tsx` 的 `cliCommand`）。CLI 的命令和 appId 不同的（Grok Build 的命令是 `grok`）要在 `cliCommand` 里加一条。

### 捷径二：授权中心的账号

一个应用有多个托管账号、每张卡绑其中一个的情况。来源键是 `Account { service, account_id }`，需要新的账号服务和展示种类。

后端：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/services/quota/key.rs` | `QuotaAccountService` 加一个成员；`QuotaSourceKey::shape` 里归到 `QuotaShape::Subscription`；测试用的 `QuotaAccountService::ALL` 也加上 | 编译器（`shape`）；`key::tests::all_lists_every_service`（`ALL`） |
| 取数函数所在的服务文件 | 按账号 id 查，返回 `SubscriptionQuota`（见“取数函数的共同约定”） | 下一行引用它 |
| `src-tauri/src/services/quota/fetch.rs` | `fetch` 的 `match service` 加一条分派 | 编译器 |
| `src-tauri/src/services/quota/refresh.rs` | `interactive_max_age` 给出自动查询的复用窗口（一般是零，每次都查；取数很慢的才给窗口） | 编译器 |
| `src-tauri/src/provider_identity.rs` | 这张卡是谁的在这里加：`CardKind` 加一个成员；`identify` 里加一条规则——什么样的卡属于这种、用哪个账号（`CardAccount::explicit` / `bound_or_default` / `follows_client_login`，读卡上绑定的账号只能用这里的 `bound`）、有没有用量配置入口（`configurable`）、没存过开关时默认查不查（`default_enabled`）、弹窗给哪些模板；副标题要写账号的种类加进 `CardKind::shows_account`。同目录 `tests.rs` 的表补上这种卡（官方 / 非官方、绑了 / 没绑、定不出账号各一条） | `CardKind` 成员：编译器（下面几处 `match` 没有 `_`）。**`identify` 的规则没人拦**：漏了这种卡就是 `Plain`，副标题写网址、额度落到通用分支 |
| `src-tauri/src/services/quota/source.rs` | `QuotaDisplay` 加一个成员（带 `account_id`）；`resolve_identified` 的 `match` 里给新的 `CardKind` 加一条：键从身份里的账号来（`account_key`），再定 `auto_query_minutes`（没有可配置间隔的用 `DEFAULT_AUTO_QUERY_MINUTES`，不定时重查给 0）和要不要看用量开关。这里不再读卡上的绑定、不认官方卡。同文件的测试表补上这种卡 | `QuotaDisplay` 成员：编译器（见下一行）。**没给新 `CardKind` 写分支没人拦**（`match` 末尾有通用的 `_`）：落到“官方卡 / 脚本”分支，不报错 |
| `src-tauri/src/frontend_parity_tests.rs` | `quota_enums` 里的 `account_services`、`displays`、`card_kinds` 各加一项；`quota_sources::cards()` 加这种卡。然后重新生成两份夹具：`CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test backend_constants_match_shared_fixture` 和 `CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test quota_sources_match_shared_fixture`，提交 `tests/config/backendConstants.json`、`tests/config/quotaSources.json` | 列表：编译器（`match` 没有 `_`）。夹具没重新生成：这两条测试。**`cards()` 里没加卡没人拦** |
| `src-tauri/src/commands/` 下这个应用的命令文件 | 加额度命令：`trigger: QuotaTrigger` 是必填参数；拼出账号键（`QuotaSourceKey::account` 自己去掉账号 id 首尾的空白），调 `quota::refresh_interactive(&app, key, trigger)`，把结果 `into_subscription()` 返回。照 `commands/kimi_oauth.rs` 的 `kimi_oauth_quota` | 没调刷新入口：`quota::tests::registered_quota_commands_fetch_through_refresh` |
| `src-tauri/src/lib.rs` | 在 `generate_handler!` 里注册这个命令 | `tests/lib/registeredCommands.test.ts`（前端调了没注册的命令） |
| `src-tauri/src/services/quota/mod.rs` | 测试里的 `QUOTA_FETCH_COMMANDS` 加上这个命令名 | `registered_quota_commands_fetch_through_refresh`（名字带 quota / usage / balance 的命令必须表态） |
| `src-tauri/src/commands/auth.rs` | 授权中心认这个服务：`ensure_auth_provider` 加一条；`QUOTA_SERVICES` 表加一行（auth provider → `QuotaAccountService`），数组长度跟着改；同文件测试里的 `removed_through_auth_center` 加上这个成员。自己有删除命令、不经授权中心通用命令的服务（Kimi 那样）不进表，在自己的删除命令成功后调 `quota::forget_account`，`removed_through_auth_center` 里写 `false` | `removed_through_auth_center`：编译器。表和它对不上：`auth::tests::auth_providers_and_quota_account_services_map_one_to_one`。**自己的删除命令里忘了调 `forget_account` 没人拦**：删掉的账号在仓库里还留着快照 |

前端：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src/lib/api/subscription.ts` | `QUOTA_ACCOUNT_SERVICES` 数组、`QuotaDisplay` 类型和它下面的 `QUOTA_DISPLAY_KIND_TABLE` 各加一项（顺序照后端的）；加命令封装（带 `trigger` 参数并传给后端） | `tests/config/backendConstants.test.ts`（取值）；`tests/lib/quotaPolicyBoundary.test.ts`（封装没带 `trigger`） |
| `src/lib/api/providers.ts` | `CARD_KINDS` 加上新的卡片种类（顺序照后端的） | `tests/config/backendConstants.test.ts` |
| `src/components/providers/ProviderCard.tsx` | `renderSubtitle` 的 `switch (identity.kind)` 给新种类加一条：副标题写账号的，用 `accountSubtitle` 或在 `ProviderCardAccountLines.tsx` 加一个按账号 id 查名字的组件（账号 id 从 `identity.account` 来）；不写账号的并进 `plain` 那一组 | typecheck（`switch` 末尾有 `satisfies never`） |
| `tests/lib/quotaPolicyBoundary.test.ts` | `QUOTA_FETCH_COMMANDS` 加上命令名（`"both"`）；“every quota fetch is issued from inside its gating query hook” 里的封装清单加上新封装 | 这条测试自己（名字像额度的命令没表态） |
| `src/lib/query/subscription.ts` | 用 `quotaQuerySpec` 声明这条查询（缓存键加带 `trigger` 的取数函数），再加查询 hook：把声明展开给 `useQuotaQuery`（不要直接用 `useQuery`），定时重查用 `autoRefetchOptions(autoQuery, autoQueryIntervalMinutes)`，间隔从参数来、不写默认值 | `quotaPolicyBoundary.test.ts`（不经 `useQuotaQuery` / `quotaQuerySpec` 调额度命令） |
| `src/components/quota/quotaRegistry.tsx` | `QUOTA_REGISTRY` 加一条，`ACCOUNT_QUOTA_KIND` 加一行映射。这种卡有用量配置入口时给条目加 `test: queryTest(...)`，用的是上一行那份查询声明 | typecheck（两处都有 `satisfies`）；`tests/components/quotaRegistry.test.tsx`（声明的缓存键和 hook 实际用的不一致）。**漏了 `test` 没人拦**：弹窗里点“测试”报“无结果” |
| 授权中心这个应用的账号区 | 账号行的额度列写 `<AccountQuota service="..." accountId={...} login={...} />`，套餐用 `useAccountQuotaPlans("...", ids)` | **没人拦** |

登记表的一条长这样（Claude 官方账号的写法）：

```tsx
claudeAccount: withAccount("claudeAccount", {
  // 卡片上的查询：正在用的那张卡按后端给的间隔定时重查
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
- `account.defaultAccountOf`：没绑账号的卡用 `"default"` 当账号 id、跟着授权中心默认账号走时给出（事件同步靠它把默认账号的新结果也写进 `"default"` 那条缓存）。
- `account.useInactiveQuota`、`account.refreshable`：只有当前登录的账号才能实时查的服务用（见 Antigravity 那一条）。

关于间隔：卡片多久定时重查一次只有一个来源——后端 `QuotaSource.auto_query_minutes`，登记表经 `autoQueryOptions(args)` 原样交给 hook；hook 和登记表里都不写默认值。授权中心的账号行不轮询，缓存比 `QUOTA_STALE_AFTER_MS`（`src/lib/query/quotaPolicy.ts`，前端唯一的时效常量）旧了才在打开页面时查一次。

不用碰：`AccountQuota.tsx`、`RefreshAllQuotaButton.tsx`、`useUsageCacheBridge.ts`（数据是 `SubscriptionQuota` 的账号服务按登记表里的 `keyPrefix` 自动同步）、额度仓库、失败分类、任何展示组件。因为身份由后端下发，下面这些也不用碰：卡片上“配置用量查询”入口出不出现（`identity.usage.configurable`）、用量配置弹窗的默认开关和模板（`UsageScriptModal.tsx` 读 `identity.usage`）、弹窗“测试”查哪个账号（按 `quotaTestSource` 经登记表发卡片那条查询）、`src/utils/providerCapabilities.ts`（里面只剩路由、切换用的判断）。

捷径二里没人拦、要自己记得的位置：

- **身份规则本身。** `identify` 里漏了新卡种不报错（见后端表格第一行）：卡片照普通卡画、额度落到通用分支。加完规则先看 `provider_identity/tests.rs` 的表和重新生成的 `quotaSources.json` 里这张卡的 `identity` 对不对。
- **跟随默认账号的服务要加 `QuotaRuntime` 字段。** 没绑账号的卡跟着授权中心默认账号走时（Codex OAuth、xAI OAuth、Copilot 那样），`source.rs` 的 `QuotaRuntime` 加一个 `<服务>_default_account` 字段，`QuotaRuntime::load_from` 从磁盘上的账号表读它，`identify` 用 `CardAccount::bound_or_default` 把它定成这张卡的账号；`frontend_parity_tests.rs` 的 `runtimes()` / `runtime_json`、`source.rs` 和 `provider_identity/tests.rs` 里的 `signed_in()` / `signed_out()` 也要补（这几处漏了编译器会拦，因为结构体字面量缺字段）。前端的 `useQuotaSourceSync`（`src/lib/query/quotaSource.ts`）盯着 `managed-auth-status` 查询，默认账号变了会让供应商列表（连同身份和来源）重新解析，不用改。后端只有在界面读过状态之后才知道当前登着谁的服务（agy 那样，登录在钥匙串里）要加进同文件的 `LEARNED_ON_FIRST_READ`，否则启动后第一次读到登录时卡片不会跟着更新。
- **查询缓存不是纯 `SubscriptionQuota` 的服务要在同步桥加分支。** `useUsageCacheBridge.ts` 的 `syncSubscription` 默认把事件里的 `SubscriptionQuota` 原样写进缓存。缓存里的数据比它多一层的（Claude 账号额度带着 `plan`）要在那里加分支，否则托盘刷新一次，卡片上多出来的那部分就被抹掉。
- **进托盘要加账号名表。** 托盘子菜单里写的账号名：是哪个号由卡片身份定（`provider_account_label` 读 `identify` 的结果，和卡片副标题同一份），名字来自 `src-tauri/src/tray.rs` 的 `TrayAccountLabels`（各服务磁盘上的账号表）。新服务的卡要在托盘里显示账号名：`TrayAccountLabels` 加一个字段、`load_from_disk` 里读它、`label` 的 `match` 里加一条（这个 `match` 没有 `_`，新增 `QuotaAccountService` 成员时编译器会拦）。跟客户端当前登录、后端只知道上一次读到的是谁的卡（没绑号的 Antigravity 官方卡）托盘不写账号，只有主窗口写。
- **`commands/auth.rs` 的 auth provider → 服务映射**见上面后端表格最后一行：经授权中心删号的服务漏了表会被测试拦住，自己删号的服务漏了 `forget_account` 没人拦。

### 特殊形状：数据装不进 SubscriptionQuota

参考 GitHub Copilot（`QuotaRaw::Copilot`，三项额度各带次数、共用一个重置日期）；CodeBuddy、WorkBuddy（积分加到期明细）是另外两个例子。Copilot 的做法是仓库里存 GitHub 回的原始用量（`services/quota/copilot.rs` 的 `CopilotQuota`），卡片、授权中心各自就地转成要画的样子，托盘经展示模型（`view.rs`）转，不为每个消费者另存一份。

在捷径二的基础上多做这些：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| 放结果类型的文件（Copilot 是 `services/quota/copilot.rs`） | 定义结果类型，能表达“没查到”（Copilot：`usage: None` 加 `failure_kind`、`error`），派生 `Serialize`（`rename_all = "camelCase"`） | 下面各处引用它 |
| `src-tauri/src/services/quota/store.rs` | `QuotaRaw`、`QuotaShape` 各加一个成员；补 `QuotaRaw` 上每个 `match`：`success`、`shape`、`stamped`（把归好的失败类别写回结果）、`to_json`（随事件下发的 JSON）、`absent`（没查过时的空结果）、`failure`（取数报错时的失败占位）；加 `impl From<新类型> for QuotaRaw`；需要时加 `as_<形状>` / `into_<形状>` | 编译器（这些 `match` 都没有 `_ =>`） |
| `src-tauri/src/services/quota/failure.rs` | `classify` 加一条：这种结果怎么算失败、归哪一类。没标成功的结果一律不算成功 | 编译器 |
| `src-tauri/src/services/quota/key.rs` | `QuotaSourceKey::shape` 把这个账号服务归到新形状 | **没人拦**：归错形状时，取数报错的失败占位、没查过时的空结果是另一种形状，命令里 `into_<形状>()` 拿不到，界面收到一句 “unexpected … shape”。在 `store::tests::transport_error_on_an_empty_key_stores_a_failed_placeholder_of_its_shape` 的键表里加上这个服务就拦得住 |
| `src-tauri/src/services/quota/refresh.rs` | `shape_name` 加一条（事件里的 `kind`） | 编译器 |
| `src-tauri/src/services/quota/fetch.rs` | 取数函数返回新类型、报错带类别（Copilot 是 `fetch_copilot` 和 `copilot_usage_failure`） | 编译器 |
| `src-tauri/src/services/quota/view.rs` | 展示模型认这种形状：`lines_of` 的 `match raw` 加一条，把结果转成额度行（Copilot 是 `copilot_lines`，三项各一行）；`plan_name`、`queried_at`、`failure_message` 各补一条。现有的行主体 / 数值种类不够用时给 `QuotaLineSubject` / `QuotaLineValue` 加成员（见“展示模型”一节）。失败不用管：统一读条目上的失败类别 | 编译器（这几个 `match` 都没有 `_ =>`） |
| `src-tauri/src/tray.rs` | 托盘要画的：`localized_line` 给新的行主体加一条，写成文字（Copilot 只画 Credits 一行）；托盘不画的形状加进 `localized_view` 开头“托盘不画”的那一条（现在是 CodeBuddy、WorkBuddy） | **没人拦**：`localized_line` 末尾有 `_ => None`，漏了就是托盘不画这一行 |
| `src-tauri/src/services/quota/mod.rs` | 测试里的 `QUOTA_VALUES` 加上 `"<新类型>>"`，别的文件自己攒一个这种类型的 map 时才拦得住 | **没人拦** |
| `src-tauri/src/frontend_parity_tests.rs` | `quota_enums::shapes` 加一项；给展示模型加了行主体 / 数值 / 档位分组的成员时，`line_subjects`、`line_values`、`tier_groups` 也各加一项。重新生成 `backendConstants.json` | 编译器；夹具没重新生成：`backend_constants_match_shared_fixture` |
| `src-tauri/src/commands/` 下的额度命令 | 结果用 `into_<形状>()` 取。Copilot 的两条命令（`copilot_get_usage`、`copilot_get_usage_for_account`）只返回原始用量本身，没查到一律报错 | 同捷径二 |
| `src/lib/api/subscription.ts` | `QUOTA_SHAPES` 加一项；展示模型加了成员时，`QuotaLineSubject` / `QuotaLineValue` 的类型和它们下面的种类表、`QUOTA_TIER_GROUPS` 跟着加 | `tests/config/backendConstants.test.ts` |
| `src/hooks/useUsageCacheBridge.ts` | 事件负载的类型加一项，加一个同步分支：把事件里的数据转成查询 hook 缓存的那种结果，写进登记表声明的键（Copilot 是 `syncCopilot`，和查询 hook 共用 `copilotQuotaFromUsage`）。不进托盘的应用只有界面自己的查询会写它的键，结果已随命令返回，可以不同步 | **没人拦**：漏了分支，托盘查到的结果界面看不到，直到界面自己下一次查 |
| `src/components/quota/quotaViews.tsx` | 写一个转行函数 `(ctx, data) => QuotaView`，登记表条目的 `toView` 用它 | typecheck（登记表条目必须有 `toView`） |

转行函数的输出是 `QuotaView`（`src/components/quota/quotaView.ts`）：

- `rows`：若干 `{ label, line }`，`line` 是 `QuotaLine`（`quotaRules.ts`）。条的长度、颜色、数值、悬停说明、重置时间、可点开的明细都在 `QuotaLine` 里表达，不用写组件。
- `failed`：写“额度查询失败”加原因。
- `note`：查成功但没有额度时的一句灰字。
- `null`：不显示。

`ctx.surface` 说明画在哪：`card` 是卡片右侧（最多两行，没有档名一列，需要的话把标签并进 `line.text`），`account` 是授权中心账号行（档名单独一列）。同一份数据在两处的差别都写在转行函数里，例如 Copilot 在卡片上略去计划不含的项。

只有交互和通用额度区差得很远时才登记成自定义渲染（`custom(...)` 加 `renderCard`）。现在只有两条：Copilot CLI 官方卡定不出账号时要说明原因，这时 ↻ 让后端重读 CLI 登录、重新解析来源，而不是刷新额度（查哪个号、定不出时 CLI 登着谁，都在后端下发的 `QuotaDisplay::CopilotCli` 里）；第三方脚本额度的结果是 `UsageResult`，有自己的模板和多套餐展开。

## 展示模型

`services/quota/view.rs` 是“原始结果 → 要画什么”在后端唯一的一份。托盘菜单、托盘面板已经用它；以后的原生展示面（桌面小组件、状态栏、命令行、本地 HTTP 接口）也用它，不用再写一遍档位分组、百分比和重置时间的提取。（供应商卡片和授权中心的 React 额度区目前仍用 `src/components/quota/` 里那套转行函数，还没迁过来。）

```text
QuotaPresentation
├─ status         lines（有行可画）| failed（写“额度查询失败”加原因）| hidden（不显示）
├─ shape          原始结果的形状（诊断用）
├─ lines[]        QuotaViewLine
│   ├─ subject    tier{group,tier} | copilot{item} | plan{planName} | credits | creditExpiry
│   │             | creditsBalance | extraUsage
│   ├─ value      percent{usedPercent,leftPercent,used,remaining,total,unit} | balance{remaining,unit}
│   │             | used{used,limit,unit} | unlimited{used} | notIncluded | expired
│   │             | expiring{amount,expiresAt}
│   ├─ resetsAt   这一行下次重置的时间（ISO 8601）
│   ├─ almostOut  还有剩余、但不到 20%（余额没有比例，不算）
│   ├─ usedUp     已用完（余额为零或欠费也算）
│   └─ groupWorst 档位行：是不是它那一组里用得最多的
├─ failure        {kind, message}：最近一次查询的失败；status 为 lines 时也可能有（见 stale）
├─ planName / resetCredits
├─ queriedAt / lastSuccessAt / lastAttemptAt
└─ stale          画的是上一次查到的结果（瞬时失败后还在展示窗口内，或这个号现在查不了）
```

几条规则（都和卡片、托盘原来的一致）：

- 没登录 / 读不到凭据是 `hidden`；其余失败是 `failed`，带着类别和取数处给的报错原文（不翻译）。
- 瞬时失败后上一次成功的结果在 `KEEP_LAST_GOOD_MS` 内照常给行，标 `stale`；过了窗口、或从没成功过是 `failed`。
- 查成功但一行都画不出来（档名都不认识、当前计划不含）是 `hidden`。
- 档位行按组的顺序排（`TIER_GROUPS`），同组的每一档都给，用得最多的那一档标 `groupWorst`。位置紧的展示面每组只画这一档（托盘就是这样），逐档列出的展示面不用看它。要让某几档在托盘上各占一行，就让它们各自成组：Antigravity 的 Gemini 5 小时 / 每周、Claude 5 小时 / 每周、Argon 每周是五个组，周限不会被同模型的 5 小时档挤掉。
- 模型里没有文案：档名、“剩余 / 已用”、金额怎么写、重置时间怎么写都是展示面自己的事。托盘的写法在 `tray.rs` 的 `localized_view` / `localized_line` 和 `TrayTexts`；托盘面板每行前面的短档名（`5h`、`7d`、`Gemini 5h`）在同文件的 `tier_short_label`，加了档位分组要在 `tier_label` 和它两处各补一条（`match` 没有 `_`，编译器会拦）。

怎么拿：

- 进程内（Rust）：`quota::view_for_card(app, provider, runtime, store)` 按卡片读，`quota::view_for_key(store, key)` 按来源键读。都只读仓库，不取数、不清快照；键由 `quota::resolve` 给出，绑了账号的卡读不到自己的键时不拿别的键顶替（#7267）。要新数据先调 `quota::refresh`（托盘悬停那样），再读。
- 经 Tauri 命令：`get_quota_view(appType, providerId, trigger, readOnly?)`（前端封装 `subscriptionApi.getQuotaView`），返回 `{ source, view }`——这张卡解析到的来源摘要和展示模型；这张卡不查额度时返回 `null`，仓库里还没有它的快照时 `view` 为 `null`。它先经统一刷新入口替这张卡刷新一次，和别的额度命令守同样的规矩（`auto` 时“只手动查询额度”拦官方账号接口、复用窗口内不重查；确定性失败以 `Ok` 返回、`view.status` 为 `failed` / `hidden`，只有瞬时的传输层失败是 `Err`）。刷新和读用的是同一个键（`quota::refresh_view`：来源只解析一次，按平台归一后先刷新再读）。`readOnly: true` 时不刷新，只读仓库里现有的快照：“复制额度诊断信息”用它列出每张卡现在的展示模型，不因此多发请求。

新展示面接入时只做两件事：拿到 `QuotaPresentation`，按自己的版面把每一行写成文字（参照 `tray.rs` 的 `localized_line`：按 `subject` 取档名，按 `value` 的种类决定写百分比、金额还是一句话）。不要读 `QuotaRaw`、不要自己拼来源键、不要自己判断失败类别。

## 托盘

托盘列出全部应用（`src-tauri/src/tray.rs` 的 `TRAY_APPS` 就是 `AppType::ALL`，新应用自动进托盘；应用页里隐藏的不列）。两类应用在托盘上不一样：

- 切换式应用（`AppSpec.additive` 为 `false`）有“在用的那张卡”：应用行写它的额度，悬停时替它刷新（`refresh_all_usage_in_tray`）。
- 累加式应用没有“在用的那张卡”（`has_current_provider`）：应用行只写已添加几家，子菜单点一家是添加（只加不减），悬停不替它查额度。启动卡、官方登录卡不是一份模型配置，点了只跳到应用页——哪些卡算这种在 `provider_identity.rs` 的 `opens_app_page`，托盘不自己比 category。托盘面板的子行照常按卡读仓库里的额度。

额度这一侧：归一成 `SubscriptionQuota` 的、脚本结果直接可用（展示模型已经把它们转成档位行和余额行，托盘的 `localized_line` 认这些行）；特殊形状见上面“特殊形状”一表里 `view.rs` 和 `tray.rs` 那两行。没查到时写什么不按形状分：`localized_view` 读展示模型里的失败类别（没登录不说话，登录过期、令牌待刷新各有一句，其余写“额度查询失败”）。需要新文案的硬编码在 `tray.rs` 的 `TrayTexts`，每种语言都要写。托盘不解释原始结果的形状：`tray.rs` 里不出现 `QuotaRaw`。账号名见捷径二末尾的 `TrayAccountLabels`；托盘不自己判断卡是谁的（读绑定账号、认官方卡、认 Copilot 卡都在 `provider_identity.rs`）。

托盘面板弹出时只替不在用的卡补查两类来源：按供应商存的（余额、套餐、脚本）和 Copilot 账号（`QuotaSource::panel_refresh_minutes`）。别的账号额度由它们自己的卡片查，面板只读仓库。

## 语言文件

新增的用户可见文案要同步 `src/i18n/locales/` 下全部 8 个文件（`zh`、`zh-TW`、`en`、`ja`、`ko`、`de`、`ru`、`tr`）。JSX 里不直接写中文。

## 必须保持的行为

- 绑了账号的卡读不到自己的键时，不回退到客户端登录或脚本的键。
- 关闭额度查询、删除卡片、删除账号、登出后，对应快照要清掉。卡片这一侧由 `quota::forget_unused` 处理，账号这一侧见捷径二后端表格最后一行。
- 开了“只手动查询额度”时不自动查官方账号额度，已有结果照常显示；第三方余额和脚本不受影响。这由 `useQuotaQuery` 和刷新入口保证，hook 里不要自己读这个设置。供应商卡片的脚本额度（`useUsageQuery`）前端不拦、只带 `trigger`，卡上存着官方模板时由后端拦下；没有快照可给时命令返回 `null`，卡片显示“点刷新查询额度”。
- 用户隐藏的应用不发起额度查询。
- 未登录、读不到凭据时不显示额度；登录过期和令牌待刷新分别提示。
- 同一个账号的额度在卡片、授权中心、托盘读的是仓库里同一个键、同一种形状。不为某个消费者另存一份转好的结果。
- 账号表里落盘的上一次额度（Antigravity、WorkBuddy）只经仓库到达读的一方：读它的只有 `load_persisted`，写它的只有各自取数成功的那一处。

## 护栏测试：各自拦什么、拦不住什么

| 测试 | 拦什么 | 拦不住什么 |
| --- | --- | --- |
| `AppType::spec` 没有 `_ =>` 分支（编译期） | 新应用漏写功能表的某一项 | 某一项写错了值 |
| `session_usage::tests::session_importers_match_app_specs` | 应用表说有用量却没登记导入器，或反过来；占位供应商名重复 | 导入器解析得对不对 |
| `app_config` 的 `app_specs_match_shared_fixture`、`tests/config/appSpecs.test.ts` | 前后端两张应用表不一致 | 两边一起写错 |
| `subscription::tests::every_official_subscription_app_has_a_fetcher` 加 `get_subscription_quota` 里没有 `_ =>` 的 `match` | 应用表说有官方订阅额度却没有取数分支（额度静默不显示），或反过来 | 取数分支本身对不对；`is_official_card` 认不认这个应用的官方卡 |
| `quota::tests::quota_snapshots_stay_in_quota_store` | 在额度模块之外自己攒一份额度缓存（按 `QUOTA_VALUES` 里的类型名认） | 新结果类型没加进 `QUOTA_VALUES` 时的私有缓存 |
| `quota::tests::quota_is_written_only_through_refresh` | 绕过刷新入口直接写额度仓库（含把落盘的结果装回仓库的 `restore`） | — |
| `quota::tests::persisted_quota_is_loaded_only_into_the_store` | 在 `load_persisted` 之外读账号表里落盘的上一次额度（`persisted_quota(`、旧的 `.last_quota(`、直接碰 `last_quota` / `quota` 字段）；在取数成功的那一处之外写它（`record_quota(`、`save_quota(`）。账号服务自己的目录里每个文件都查：只有访问器本身和那一处写入可以碰，取数函数自己读盘也过不了 | 新的账号服务另起一个名字不同的落盘字段 |
| `quota::view` 的测试 | 每种形状转成的行（分组与 `groupWorst`、取整、快用完 / 已用完、余额、过期、Copilot 三项、积分与到期）、失败与 keep-last-good 的状态、按卡片只读自己的键、下发的 JSON 形状 | 新形状没加用例时它的行 |
| `quota::refresh` 的 `refresh_view_follows_the_refresh_policies_and_reads_the_refreshed_key`、`last_known_*` | `get_quota_view` 的核心不守刷新策略（“只手动查询额度”、确定性失败以 `Ok` 返回、瞬时失败是 `Err`、只读不取数）；装回落盘结果时盖掉刚查到的、或把刚删掉的账号装回来 | 命令本体（要应用句柄） |
| `tray::tests`（额度文字那一组） | 托盘把展示模型写成的文字逐字不变（各语言的档名、剩余 / 已用、余额、过期、失败原因、重置说明） | 托盘不画的行（Copilot 的补全和聊天、积分） |
| `quota::tests::quota_source_is_resolved_only_here` | 在别处按用量开关、模板、绑定账号自己判断额度来源（按几个函数名和写法认） | 换个写法的来源判断 |
| `provider_identity::tests::card_identity_is_decided_only_here` | 托盘（`tray.rs`、`tray_panel.rs`）、命令层（`commands/`）、额度模块（`services/quota/`）自己读卡上绑定的账号（`managed_account_id_for`、`.auth_binding`、`github_account_id`）、认 Copilot / OAuth / 官方登录卡（`is_github_copilot()`、`is_copilot_url(`、`ProviderKind::of(`、`is_codex_oauth()`、`is_xai_oauth()`、`is_codex_official_provider(`、`grok_direct::bound_account(`、`agy_direct::bound_account_id(`）；托盘和命令层另外不能比 category 认官方卡（`has_official_category()`、`== Some("official")`）。额度模块同样不能比 category（“账号定不出时沿用脚本路径”问 `CardIdentity::declared_official`）。有意留下的读取列在 `ALLOWED` 里并写明原因 | 这几个目录之外的文件（切换、代理转发照常读卡上的字段）；换个写法（比如自己解析 `settings_config` 里的地址）的身份判断 |
| `provider_identity` 的规则测试表 | 每种卡的身份（官方 / 非官方、各账号服务、卡上绑的 / 跟默认账号 / 跟客户端登录 / 定不出账号、Copilot 卡的三种认法、用量入口与默认开关）被改坏 | 没写进表的新卡种 |
| `quota::tests::registered_quota_commands_fetch_through_refresh` | 注册了名字带 quota / usage / balance 的命令却没表态；名单里的额度命令函数体不调刷新入口 | 名字不带这三个词、又直接取数的命令 |
| `quota::failure` 的测试 | 把 5xx 当成登录过期，或把没标成功的结果当成成功 | 取数处标错类别 |
| `quota::store` / `quota::refresh` 的测试 | 每种形状的读写、失败占位、keep-last-good；“只手动查询额度”下自动触发不取数；确定性失败覆盖旧数据、瞬时失败不覆盖 | 新形状没加用例时它的这些行为 |
| `quota::source` 的规则测试表、`every_card_kind_has_a_concrete_auto_query_interval` | 来源解析的规则被改坏；某种卡的定时重查间隔变了 | 没写进表的新卡种 |
| `commands::auth` 的 `auth_providers_and_quota_account_services_map_one_to_one` | 加了账号服务，却没说明它的账号删除、登出时在哪里清快照 | 写了 `false`（自己删号）却没调 `forget_account` |
| `frontend_parity_tests` 的 `backend_constants_match_shared_fixture`、`tests/config/backendConstants.test.ts` | 后端的展示方式、账号服务、失败类别、结果形状、卡片种类、账号的绑定方式和定不出的原因、用量模板集、展示模型的状态 / 档位分组 / Copilot 三项 / 行主体 / 行数值、展示模型各类型的字段名（夹具里的 `quotaViewSamples`：每种行主体、行数值各一份样本，加一份 `get_quota_view` 的完整结果）、`KEEP_LAST_GOOD_MS` 和前端手抄的不一致 | 字段的取值类型（只比字段名） |
| `frontend_parity_tests` 的 `quota_sources_match_shared_fixture` | 身份或来源解析的规则变了（夹具卡片算出的身份、额度来源、“测试”来源和提交的 `quotaSources.json` 不同）。前端卡片、弹窗测试从这份夹具取身份，没有“前端再算一遍”可比 | 夹具里没有的卡 |
| `quotaRegistry.tsx` 的 `satisfies`（typecheck） | 后端加了展示种类或账号服务，前端登记表没加 | — |
| `tests/components/quotaRegistry.test.tsx` | 登记表声明的缓存键和查询 hook 实际用的不一致；账号行画不出来；卡片没按后端给的间隔轮询、账号行在轮询 | 新种类没加进用例表时它的间隔 |
| `tests/components/ProviderCard.quotaSource.test.tsx` | `ProviderCard.tsx` 里重新出现来源判断或按服务引入额度组件；`ProviderCard.tsx`、`ProviderCardAccountLines.tsx`、`UsageScriptModal.tsx`、`CopilotCliQuotaFooter.tsx` 从卡上的字段推身份：读绑定账号（`authBinding`、`resolveManagedAccountId`、`githubAccountId`）、`providerType`、`category`，调本地的官方卡 / Copilot / Codex 判断函数，自己找默认账号（`default_account_id`） | 这四个文件之外的组件（表单、切换、终端入口照常读卡上的字段）；按 `settingsConfig` 里的字段另起一套判断（这几个文件要读它取模型名、地址和凭据，没法整体禁掉） |
| `tests/hooks/useUsageCacheBridge.test.tsx` | 事件没写进查询 hook 实际用的键（含默认账号的 `"default"` 那条） | 新形状没加同步分支 |
| `tests/lib/quotaPolicyBoundary.test.ts` | 前端别处读“只手动查询额度”设置，或自己加复用窗口、强制刷新旁路；查询 hook 里不经 `useQuotaQuery` / `quotaQuerySpec` 直接调额度命令；查询声明写在 `lib/query/` 之外、官方账号额度的声明交给了只由后端把关的 hook、登记表之外的地方发一次性的手动查询；`src/lib/api/` 里新加的额度封装没进额度命令名单，或没把 `trigger` 传给后端；用户点了才发的调用没带 `manual` | 把一份查询声明的 `queryFn` 拆出来自己调 |
| `tests/lib/registeredCommands.test.ts` | 注册了没有前端调用方的命令，或前端调了没注册的命令 | — |
| `tests/config/localeParity.test.ts` | 语言文件的键不齐；JSX 里直接写了中文 | 档名没登记进 `TIER_I18N_KEYS` |

新增展示种类后记得在 `tests/components/quotaRegistry.test.tsx` 的用例表里补上它（种类和账号服务的清单取自 `backendConstants.json`，不用手写），并给 `source.rs` 的规则测试表加用例。前端卡片、用量弹窗测试要画这种卡时，用 `tests/utils/quotaSource.ts` 的 `seedResolvedCard(queryClient, appId, provider, runtime)` 把 `quotaSources.json` 里后端算好的身份和来源放进列表缓存（要断言某一项用 `resolvedCard`），不要在测试里模仿后端的规则；夹具里缺这张卡就加进 `quota_sources::cards()`。没绑账号、跟默认账号的卡用 `"signedIn"` 这份状态，授权中心账号的 mock 用夹具里的默认账号 id（`cx-default`、`gh-default`、`xai-default`、`agy-active`）。列表类测试的 msw 默认处理（`get_provider_cards`）对夹具里有的卡下发同一份，其余照普通第三方卡。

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

排查“托盘和主窗口显示的额度不一样”“这张卡为什么不查额度”：设置 → 数据 → 应用诊断日志 → “复制额度诊断信息”，得到“只手动查询额度”开没开、额度仓库里每个键的形状、成败、现在还展不展示、时间戳和失败类别，以及界面上显示着的各应用下每张卡解析到的来源（键、展示种类、是不是官方接口；账号与供应商 id 已打码）和它现在的展示模型（画成什么、各行是什么、是不是上一次的结果、失败类别、查询时间；不含数值、套餐名和报错原文，只读仓库、不发请求）。“这张卡为什么写的是这个账号 / 没有用量配置入口”看 `get_provider_cards` 返回里这张卡的 `identity`。日志级别调到 debug 时，刷新入口每次的决定（被策略拦下、复用快照、取了数、报错及类别）各记一行 `[Quota]`。
