//! agent 的两份配置：会话级设置（SessionAgentSettings）与出生事实（BirthRecord），
//! 合起来是 agents 行 config 列的那一段 JSON（AgentRecord）。
//!
//! 会话级设置运行中可调：模型、采样、思考档位、可选来源开关，主 agent 与每个子 agent
//! 各一份，随登记行持久化。出生事实出生时定下、运行中不改：能存的那部分随同一行
//! 落库（工作目录、预算、身份段、两份工具名单）；运行时才知道的（id、作用域、
//! 初始消息、取消令牌、用户上下文）与每次出生从产品设置现取的数（上下文额度、
//! 工具声明预算）由出生点直接填进内核的 AgentProfile。
//!
//! 思考档位的四层合流（会话 > 模型 > 端点 > 全局，再按模型声明的支持集夹取）也在这里：
//! 它围着会话级的那一个字段转，取接口那一轮与名册、自检都调这一个函数。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use wem_agent_core::agent::runtime::AgentRuntime;
use wem_agent_core::model::ThinkingLevel;

/// 一个 agent（主或子）的会话级设置：运行中可调的那几样
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionAgentSettings {
    /// 模型名；空串 = 跟随全局默认（`[agent].model`）
    #[serde(default)]
    pub model: String,
    /// 会话创建时显式给的采样温度；None = 没给（端点写死的、全局默认的按序生效）
    #[serde(default)]
    pub temperature: Option<f32>,
    /// 会话级思考档位，四层里最细的一层（会话 > 模型 > 端点 > 全局）。
    /// None = 跟随下层；写了模型不支持的档会在生效时夹取，夹过的事实进名册与自检
    #[serde(default)]
    pub thinking: Option<ThinkingLevel>,
    /// 可选来源的开关记录（id 如 mcp:github）。活的状态在注册表里（全进程一份，每个
    /// agent 的下一步都按它解析）：出生时把这里记的推进注册表，source_set_enabled 拨
    /// 开关时同步记在这里——重启后靠它把开关恢复。核心来源不需要列出
    #[serde(default)]
    pub enabled_sources: Vec<String>,
    /// 全局助手会话（桌面端 ✦ 入口）：folder 归 NULL、working_dir 落
    /// ~/.wem/workspace。随登记行持久化，resume 自动恢复。
    #[serde(default)]
    pub is_global: bool,
}

/// 出生事实里能存下来的那部分：这个 agent 在哪干活、预算多少、身份段怎么覆盖、
/// 能用哪些工具（允许与拒绝两份名单）。
///
/// 不存的是运行时才知道的（id、作用域、初始消息、取消令牌、用户上下文）与每次出生
/// 从产品设置现取的数（上下文额度、工具声明预算）——它们由出生点填进 AgentProfile
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BirthRecord {
    pub working_dir: PathBuf,
    /// 单次 Run 的 input+output 累计硬上限；上下文窗口额度由全局角色配置控制
    #[serde(default)]
    pub budget_tokens: Option<u64>,
    /// 角色定义的覆盖（None = 默认身份段）；子 agent 的身份段也落在这里
    #[serde(default)]
    pub system_prompt_override: Option<String>,
    /// 允许名单：None = 全部（主 agent），Some = 只给这些（子 agent 由派发路径算好，
    /// 落库的是定稿的那一份）。名字按注册表的规范名写，别名也认
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// 拒绝名单：允许名单之内的也拿不到。主 agent 用它排除回传通道，子 agent 给空
    #[serde(default)]
    pub denied_tools: Vec<String>,
}

impl Default for BirthRecord {
    fn default() -> Self {
        Self {
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            budget_tokens: None,
            system_prompt_override: None,
            allowed_tools: None,
            denied_tools: Vec::new(),
        }
    }
}

impl BirthRecord {
    /// 从运行时投影：运行时上的字段就是出生档案在内存里的那一份，这里取其中能存的
    /// 几个——派生子 agent（继承主 agent 的事实）与名册自检都从这里取
    pub(crate) fn from_runtime(runtime: &AgentRuntime) -> Self {
        Self {
            working_dir: runtime.working_dir.clone(),
            budget_tokens: runtime.budget_tokens,
            system_prompt_override: runtime.system_prompt_override.clone(),
            allowed_tools: runtime.allowed_tools.clone(),
            denied_tools: runtime.denied_tools.clone(),
        }
    }
}

/// agents 行 config 列的形状：会话级设置一段、出生事实一段
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentRecord {
    #[serde(default)]
    pub settings: SessionAgentSettings,
    #[serde(default)]
    pub birth: BirthRecord,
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

    /// 登记行的那段 JSON 两段各有名字；缺段的旧行与只有一段的行都读得出来（缺的那段
    /// 走缺省），坏在别处才报错
    #[test]
    fn an_agent_record_round_trips_as_two_named_sections() {
        let record = super::AgentRecord::default();
        let json = serde_json::to_string(&record).expect("序列化");
        assert_eq!(
            serde_json::from_str::<super::AgentRecord>(&json).expect("反序列化"),
            record
        );
        assert!(
            json.contains(r#""settings""#) && json.contains(r#""birth""#),
            "{json}"
        );
        let only_settings: super::AgentRecord =
            serde_json::from_str(r#"{"settings":{}}"#).expect("缺出生段走缺省");
        assert_eq!(only_settings.birth, super::BirthRecord::default());
    }
}
