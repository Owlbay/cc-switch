use std::str::FromStr;

use serde::Serialize;

use crate::error::DomainError;

/// 应用类型。不走 serde：输出用 [`AppType::as_str`]，解析只走 [`FromStr`]（唯一的别名表）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AppType {
    Claude,
    ClaudeDesktop,
    Codex,
    Gemini,
    GrokBuild,
    OpenCode,
    OpenClaw,
    Hermes,
    Pi,
    Mcode,
    Kimi,
    Dsh,
    Agy,
    Omp,
    Copilot,
    WorkBuddy,
    Codebuddy,
    ZCode,
    Qoder,
}

/// 一个应用支持哪些功能。每个应用都在 [`AppType::spec`] 里写全每一项，新增应用时漏写
/// 就编译不过。前端 `src/config/appSpecs.ts` 的 `APP_SPECS` 有同样的几项，
/// `tests/config/appSpecs.json` 由这里的测试生成，前端测试拿它比对两边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSpec {
    /// 序列化、命令参数和前端用的应用 ID
    pub id: &'static str,
    /// 累加式：供应商并存在一个 live 文件里，可以各自启用。
    ///
    /// GitHub Copilot CLI 是混合的：自带模型卡累加式写进 `providers.json`，官方登录卡仍是
    /// 启动式（只打开终端、不写文件，启动时照旧从 settings.json 导入）。
    pub additive: bool,
    /// 有完整的本地路由和故障转移（`proxy_config` 行）
    pub local_proxy: bool,
    /// 有设备级的直连 / 路由模式（`live-state.json`，`mode::controller`）。Claude Desktop 经
    /// 同一个路由服务转发，但没有 `proxy_config` 行、不做故障转移，所以只有这一项。
    pub route_mode: bool,
    /// 支持 Stack 模式（`mode::stack`）
    pub stack: bool,
    /// 支持桌面端安装探测与优雅重启（只给改了配置必须重启的桌面版做）
    pub desktop_app: bool,
    /// 改写客户端配置后要提示重启才能生效。累加式一律为 false：DSH、ZCode、WorkBuddy 和
    /// OpenCode 2.x 会自己重读配置；OpenCode 1.x 不会，由用户自己重启
    pub restart_to_apply: bool,
}

impl AppType {
    /// 这个应用的功能表。不要加 `_ =>` 分支：新增应用必须在这里写全每一项。
    pub const fn spec(&self) -> AppSpec {
        match self {
            AppType::Claude => AppSpec {
                id: "claude",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::ClaudeDesktop => AppSpec {
                id: "claude-desktop",
                additive: false,
                local_proxy: false,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            AppType::Codex => AppSpec {
                id: "codex",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            AppType::Gemini => AppSpec {
                id: "gemini",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: false,
                desktop_app: false,
                restart_to_apply: true,
            },
            AppType::GrokBuild => AppSpec {
                id: "grokbuild",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: false,
                desktop_app: false,
                restart_to_apply: true,
            },
            AppType::OpenCode => AppSpec {
                id: "opencode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::OpenClaw => AppSpec {
                id: "openclaw",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Hermes => AppSpec {
                id: "hermes",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Pi => AppSpec {
                id: "pi",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Mcode => AppSpec {
                id: "mcode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Kimi => AppSpec {
                id: "kimi",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Dsh => AppSpec {
                id: "dsh",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Agy => AppSpec {
                id: "agy",
                additive: false,
                local_proxy: true,
                route_mode: true,
                stack: true,
                desktop_app: true,
                restart_to_apply: true,
            },
            AppType::Omp => AppSpec {
                id: "omp",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Copilot => AppSpec {
                id: "copilot",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::WorkBuddy => AppSpec {
                id: "workbuddy",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::Codebuddy => AppSpec {
                id: "codebuddy",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            AppType::ZCode => AppSpec {
                id: "zcode",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
            // 国际版、国内版是同一个应用，按设备设置 `qoderEdition` 选数据目录和 CLI。
            // 累加式（同 Kimi）：卡片存库，「添加」写进所选版本 settings.json 的 providers。
            AppType::Qoder => AppSpec {
                id: "qoder",
                additive: true,
                local_proxy: false,
                route_mode: false,
                stack: false,
                desktop_app: false,
                restart_to_apply: false,
            },
        }
    }

    pub fn as_str(&self) -> &str {
        self.spec().id
    }

    /// 应用全称（产品名，不翻译）。Claude 与 Claude Desktop、Pi 与 Oh My Pi
    /// 必须能区分，用户可见的错误文案和托盘菜单都用它，不要另建映射。
    pub fn display_name(&self) -> &'static str {
        match self {
            AppType::Claude => "Claude Code",
            AppType::ClaudeDesktop => "Claude Desktop",
            AppType::Codex => "Codex",
            AppType::Gemini => "Gemini CLI",
            AppType::GrokBuild => "Grok Build",
            AppType::OpenCode => "OpenCode",
            AppType::OpenClaw => "OpenClaw",
            AppType::Hermes => "Hermes",
            AppType::Pi => "Pi",
            AppType::Mcode => "MiniMax Code",
            AppType::Kimi => "Kimi Code",
            AppType::Dsh => "DeepSeek Harness",
            AppType::WorkBuddy => "WorkBuddy",
            AppType::Agy => "Antigravity",
            AppType::Omp => "Oh My Pi",
            AppType::Copilot => "Copilot CLI",
            AppType::Codebuddy => "CodeBuddy CLI",
            AppType::ZCode => "ZCode",
            AppType::Qoder => "Qoder CLI",
        }
    }

    /// 所有应用，按默认顺序
    pub const ALL: [AppType; 19] = [
        AppType::Claude,
        AppType::ClaudeDesktop,
        AppType::Codex,
        AppType::Gemini,
        AppType::GrokBuild,
        AppType::OpenCode,
        AppType::OpenClaw,
        AppType::Hermes,
        AppType::Pi,
        AppType::Mcode,
        AppType::Kimi,
        AppType::Dsh,
        AppType::Agy,
        AppType::Omp,
        AppType::Copilot,
        AppType::WorkBuddy,
        AppType::Codebuddy,
        AppType::ZCode,
        AppType::Qoder,
    ];

    pub fn all() -> impl Iterator<Item = AppType> {
        Self::ALL.into_iter()
    }

    /// 按设置里的 `appOrder` 排好的全部应用（与前端 `orderAppIds` 同一规则）：保存的 ID
    /// 依次在前，不认识的和重复的忽略；没保存的应用插在默认顺序里它前一个应用之后，
    /// 前面都没有就放最前。
    pub fn ordered(saved: Option<&[String]>) -> Vec<AppType> {
        let mut ordered: Vec<AppType> = Vec::with_capacity(Self::ALL.len());
        for id in saved.unwrap_or_default() {
            if let Some(app) = Self::ALL.iter().find(|app| app.as_str() == id) {
                if !ordered.contains(app) {
                    ordered.push(app.clone());
                }
            }
        }
        for (index, app) in Self::ALL.iter().enumerate() {
            if ordered.contains(app) {
                continue;
            }
            let at = Self::ALL[..index]
                .iter()
                .rev()
                .find_map(|prev| ordered.iter().position(|o| o == prev))
                .map_or(0, |pos| pos + 1);
            ordered.insert(at, app.clone());
        }
        ordered
    }
}

impl std::fmt::Display for AppType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AppType {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_lowercase();
        match normalized.as_str() {
            "claude" => Ok(AppType::Claude),
            "claude-desktop" | "claude_desktop" | "claudedesktop" => Ok(AppType::ClaudeDesktop),
            "codex" => Ok(AppType::Codex),
            "gemini" => Ok(AppType::Gemini),
            "grokbuild" | "grok-build" | "grok_build" | "grok" => Ok(AppType::GrokBuild),
            "opencode" => Ok(AppType::OpenCode),
            "openclaw" => Ok(AppType::OpenClaw),
            "hermes" => Ok(AppType::Hermes),
            "pi" => Ok(AppType::Pi),
            "mcode" => Ok(AppType::Mcode),
            "kimi" | "kimi-code" => Ok(AppType::Kimi),
            "dsh" | "deepseek-harness" => Ok(AppType::Dsh),
            "agy" | "antigravity" | "antigravity-cli" => Ok(AppType::Agy),
            "omp" | "oh-my-pi" | "oh_my_pi" | "ohmypi" => Ok(AppType::Omp),
            "copilot" | "copilot-cli" | "github-copilot" | "github-copilot-cli" => {
                Ok(AppType::Copilot)
            }
            "workbuddy" | "work-buddy" | "work_buddy" => Ok(AppType::WorkBuddy),
            "codebuddy" | "codebuddy-code" | "codebuddy_code" => Ok(AppType::Codebuddy),
            "zcode" | "z-code" | "z_code" => Ok(AppType::ZCode),
            "qoder" | "qoder-cli" | "qodercli" => Ok(AppType::Qoder),
            other => Err(DomainError::localized(
                "unsupported_app",
                format!("不支持的应用标识: '{other}'。可选值: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder。"),
                format!("Unsupported app id: '{other}'. Allowed: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder."),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 错误文本快照：必须与迁移前 `AppError::Localized` 的输出逐字一致。
    #[test]
    fn unsupported_app_error_text_is_stable() {
        let err = AppType::from_str("bogus").unwrap_err();
        assert_eq!(
            err.to_string(),
            "不支持的应用标识: 'bogus'。可选值: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder。 (Unsupported app id: 'bogus'. Allowed: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder.)"
        );
        assert!(matches!(
            err,
            DomainError::Localized {
                key: "unsupported_app",
                ..
            }
        ));
    }
}
