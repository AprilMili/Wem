//! AgentConfig — 一个 agent 的能力面：模型、采样、思考档位、工具白名单、工作目录、上下文策略。
//!
//! 会话行里存的就是它（agents 表的 config 列），也是 AgentView.config 的内核那一份。
//! 出线的那一份在 wem-protocol 的 wire/agent/config，由 daemon 投影；两条形状各自
//! 独立，一边改字段另一边编译不过。
//!
//! 思考档位的四层合流（会话 > 模型 > 端点 > 全局，再按模型声明的支持集夹取）也在这里：
//! 它围着会话级的那一个字段转，取接口那一轮与名册、自检都调这一个函数。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use wem_agent_core::agent::runtime::ContextPolicy;
use wem_agent_core::model::ThinkingLevel;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub model: String,
    /// 会话创建时显式给的采样温度；None = 没给（端点写死的、全局默认的按序生效）
    #[serde(default)]
    pub temperature: Option<f32>,
    /// 工具白名单：运行时配置，不落盘。
    ///
    /// 一旦持久化，会话就会携带创建当时的工具集快照，工具改名后旧名在集合
    /// 求交时被静默剔除，子 agent 继承到残缺名单（实测：八个子 agent 里五个
    /// 拿不到 read_file，被迫绕过读前守卫）。子 agent 的收窄改由 spawn 参数
    /// 在运行时给出；会话行里的旧值反序列化时直接忽略，工具面永远按当前
    /// 注册表算
    #[serde(skip)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub system_prompt_override: Option<String>,
    pub working_dir: PathBuf,
    /// 上下文策略（None = 用全局默认）
    #[serde(default)]
    pub context_policy: Option<ContextPolicy>,
    /// 全局助手会话（桌面端 ✦ 入口）：folder 归 NULL、working_dir 落
    /// ~/.wem/workspace。随 agent_joined 事件持久化，resume 自动恢复。
    #[serde(default)]
    pub is_global: bool,
    /// 会话级思考档位，四层里最细的一层（会话 > 模型 > 端点 > 全局）。
    /// None = 跟随下层；写了模型不支持的档会在生效时夹取，夹过的事实进名册与自检
    #[serde(default)]
    pub thinking: Option<ThinkingLevel>,

    /// 单次 Run 的 input+output 累计硬上限；上下文窗口额度由全局角色配置控制
    #[serde(default)]
    pub budget_tokens: Option<u64>,

    /// 已启用的可选来源 id。核心来源不需要列出；空列表表示仅使用核心能力
    #[serde(default)]
    pub enabled_sources: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            temperature: None,
            allowed_tools: vec![],
            system_prompt_override: None,
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            context_policy: None,
            is_global: false,
            thinking: None,

            budget_tokens: None,

            enabled_sources: Vec::new(),
        }
    }
}

// ─── 思考档位的合流 ─────────────────────────────────────────

/// 选中档位的那一层：会话 > 模型 > 端点 > 全局
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingLayer {
    Session,
    Model,
    Endpoint,
    Global,
}

/// 合流的结果：要的是哪一档、实际按哪一档生效、要的档来自哪一层
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveThinking {
    /// 合流选出来、夹取之前的那一档：自检靠它说清「请求的 X 按 Y 生效」
    pub requested: ThinkingLevel,
    pub level: ThinkingLevel,
    /// 要的档来自哪一层（夹没夹过不在这里：看 is_clamped）
    pub layer: ThinkingLayer,
}

impl EffectiveThinking {
    /// 要的档模型不支持、被夹到了别的档（往上没有可用的就退成 off）。
    /// 与「来自哪一层」分开：全局默认被模型适配不算配置错，显式设的档被夹才是
    pub fn is_clamped(&self) -> bool {
        self.level != self.requested
    }
}

/// 四层取第一个指定了的：会话 > 模型 > 端点 > 全局；再按模型声明的支持集夹取。
/// 取接口那一轮与名册、自检都调它，合流只有这一处。
///
/// supported 是模型声明支持的思考档（不含 off：关闭恒可用）。要的档不在里面，就从它
/// 往上找最近的可用档；往上没有可用的退成 off，不往下降：要 high 而模型只有 low 时
/// 悄悄换成 low 等于替用户改了主意，关掉并标出来更老实。两种夹取都是
/// level != requested（is_clamped）
pub fn resolve_thinking(
    session: Option<ThinkingLevel>,
    model: Option<ThinkingLevel>,
    endpoint: Option<ThinkingLevel>,
    global: ThinkingLevel,
    supported: &[ThinkingLevel],
) -> EffectiveThinking {
    let (requested, layer) = match (session, model, endpoint) {
        (Some(level), _, _) => (level, ThinkingLayer::Session),
        (None, Some(level), _) => (level, ThinkingLayer::Model),
        (None, None, Some(level)) => (level, ThinkingLayer::Endpoint),
        (None, None, None) => (global, ThinkingLayer::Global),
    };
    let level = if requested == ThinkingLevel::Off {
        ThinkingLevel::Off
    } else {
        ThinkingLevel::ALL
            .iter()
            .copied()
            // 从要的那一档起（含）：先跳过比它低的
            .skip_while(|level| *level != requested)
            .find(|level| supported.contains(level))
            .unwrap_or(ThinkingLevel::Off)
    };
    EffectiveThinking {
        requested,
        level,
        layer,
    }
}

// ─── 上下文额度 ───────────────────────────────────────────────

/// [agent] 段的两档上下文额度：主 agent 与子 agent 各一份。
///
/// None 或 0 表示采用当前模型声明的上下文窗口；配置值大于模型窗口时，
/// 实际仍按模型窗口执行。两类 Agent 分别计算自己的有效额度。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextLimits {
    pub main_max_tokens: Option<u32>,
    pub sub_agent_max_tokens: Option<u32>,
}

impl ContextLimits {
    /// 某个角色的额度上限：角色是装配方自己的事实（它知道在配谁），
    /// 选好档之后内核只收这一个数
    pub fn max_tokens_for(&self, kind: super::AgentKind) -> Option<u32> {
        match kind {
            super::AgentKind::Main => self.main_max_tokens,
            super::AgentKind::Sub => self.sub_agent_max_tokens,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextLimits, EffectiveThinking, ThinkingLayer, resolve_thinking};
    use crate::agent::AgentKind;
    use wem_agent_core::model::ThinkingLevel::{self, High, Low, Medium, Off};

    /// 两档各管各的：按角色取，不看另一档
    #[test]
    fn each_role_takes_its_own_tier() {
        let limits = ContextLimits {
            main_max_tokens: Some(120_000),
            sub_agent_max_tokens: Some(60_000),
        };
        assert_eq!(limits.max_tokens_for(AgentKind::Main), Some(120_000));
        assert_eq!(limits.max_tokens_for(AgentKind::Sub), Some(60_000));
    }

    fn resolved(
        requested: ThinkingLevel,
        level: ThinkingLevel,
        layer: ThinkingLayer,
    ) -> EffectiveThinking {
        EffectiveThinking {
            requested,
            level,
            layer,
        }
    }

    /// 四层取第一个指定了的：会话压过模型，模型压过端点，端点压过全局
    #[test]
    fn the_first_layer_that_names_a_level_wins() {
        let all = [Low, Medium, High];
        assert_eq!(
            resolve_thinking(Some(Low), Some(High), Some(Medium), Off, &all),
            resolved(Low, Low, ThinkingLayer::Session)
        );
        assert_eq!(
            resolve_thinking(None, Some(High), Some(Medium), Off, &all),
            resolved(High, High, ThinkingLayer::Model)
        );
        assert_eq!(
            resolve_thinking(None, None, Some(Medium), Off, &all),
            resolved(Medium, Medium, ThinkingLayer::Endpoint)
        );
        assert_eq!(
            resolve_thinking(None, None, None, Off, &all),
            resolved(Off, Off, ThinkingLayer::Global)
        );
    }

    /// 要的档模型不支持：向上夹到最近的可用档（is_clamped）；往上没有可用的退成 off。
    /// 关闭恒可用，不经夹取。层照旧是选中的那一层，全局默认撞上不思考的模型也是夹取
    #[test]
    fn an_unsupported_level_clamps_upward_and_says_so() {
        let clamped = |requested: ThinkingLevel, level: ThinkingLevel, layer: ThinkingLayer| {
            let effective = resolved(requested, level, layer);
            assert!(effective.is_clamped(), "{effective:?}");
            effective
        };
        assert_eq!(
            resolve_thinking(Some(Low), None, None, Medium, &[Medium, High]),
            clamped(Low, Medium, ThinkingLayer::Session)
        );
        assert_eq!(
            resolve_thinking(Some(Medium), None, None, Medium, &[High]),
            clamped(Medium, High, ThinkingLayer::Session)
        );
        assert_eq!(
            resolve_thinking(Some(High), None, None, Medium, &[Low]),
            clamped(High, Off, ThinkingLayer::Session)
        );
        assert_eq!(
            resolve_thinking(Some(Medium), None, None, Medium, &[]),
            clamped(Medium, Off, ThinkingLayer::Session)
        );
        assert_eq!(
            resolve_thinking(None, None, None, Medium, &[]),
            clamped(Medium, Off, ThinkingLayer::Global)
        );
        let off_by_choice = resolve_thinking(Some(Off), None, None, Medium, &[]);
        assert_eq!(off_by_choice, resolved(Off, Off, ThinkingLayer::Session));
        assert!(!off_by_choice.is_clamped(), "主动关掉不是夹取");
    }
}
