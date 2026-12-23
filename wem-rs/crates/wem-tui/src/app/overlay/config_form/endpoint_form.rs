//! 配置表单里 provider 的行：一个端点、它名下的模型、编辑页的字段行。

use serde_json::Value;

/// 选项（←→ 切换）：名字从 ModelApiKind 派生——手抄一份的下场是
/// 加了新协议没人提醒，表单里永远切不到
pub fn protocols() -> [&'static str; 3] {
    let mut out = [""; 3];
    for (i, w) in wem_protocol::settings::ModelApiKind::ALL
        .into_iter()
        .enumerate()
    {
        out[i] = w.as_str();
    }
    out
}

/// 一个模型的能力声明。协议里 capabilities 的五项都要写（缺一项要么 serde 报
/// missing field，要么装配时按模型点名报错），所以每一项在表单里都得有地方编
#[derive(Debug, Clone, PartialEq)]
pub struct ModelForm {
    pub id: String,
    /// 上下文窗口（token）。0 = 还没填（保存前校验会点名）
    pub context_window: u32,
    pub max_output: u32,
    /// input.image；input.text 恒真（Wem 的端点都是文本模型）
    pub image: bool,
    /// 支持的思考档：逗号分隔，空 = 这个模型不思考
    pub thinking_levels: String,
    /// 每百万 token 的价格，文本形态（空 = 0）。浮点输入框不友好，保存时解析
    pub cost_in: String,
    pub cost_out: String,
    /// 动态工具更新档位：none / addition_only（←→ 切换）
    pub tool_updates: String,
}

impl ModelForm {
    /// 新加一行：只有 id，能力全空——保存前校验会逐项点名，不留静默默认值
    pub fn blank(id: &str) -> Self {
        Self {
            id: id.to_string(),
            context_window: 0,
            max_output: 0,
            image: false,
            thinking_levels: String::new(),
            cost_in: String::new(),
            cost_out: String::new(),
            tool_updates: "none".into(),
        }
    }

    /// 思考档位：逗号分隔的档位名，空 = 这个模型不思考。不认识的档位当场点名——
    /// 协议只认 off / low / medium / high，写错了保存不下去
    pub(super) fn levels(
        &self,
    ) -> Result<Vec<wem_protocol::settings::ThinkingLevelConfig>, String> {
        use wem_protocol::settings::ThinkingLevelConfig;
        self.thinking_levels
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|name| {
                ThinkingLevelConfig::from_str_name(name).ok_or_else(|| {
                    format!(
                        "模型 '{}' 的思考档位不认识：'{name}'（只认 off / low / medium / high，逗号分隔）",
                        self.id
                    )
                })
            })
            .collect()
    }

    /// 价格两项（每百万 token）。空 = 0；写了却解析不出来就退回并说清哪一项
    pub(super) fn cost(&self) -> Result<(f64, f64), String> {
        let parse = |s: &str, which: &str| -> Result<f64, String> {
            let t = s.trim();
            if t.is_empty() {
                return Ok(0.0);
            }
            t.parse::<f64>()
                .map_err(|_| format!("模型 '{}' 的 {which} 不是数字：{t}", self.id))
        };
        Ok((
            parse(&self.cost_in, "cost.input_per_million")?,
            parse(&self.cost_out, "cost.output_per_million")?,
        ))
    }

    /// 动态工具更新档位：协议只认 none / addition_only
    pub(super) fn tool_update(&self) -> Result<wem_protocol::settings::ToolUpdateConfig, String> {
        let name = self.tool_updates.trim();
        wem_protocol::settings::ToolUpdateConfig::from_str_name(name).ok_or_else(|| {
            format!(
                "模型 '{}' 的 tool_updates 不认识：'{name}'（只认 none / addition_only）",
                self.id
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EndpointForm {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    /// 打码值（***尾4）= 未修改原样传回；空串 = 清除；其他 = 新 key
    pub api_key: String,
    pub env_key: String,
    pub models: Vec<ModelForm>,
    /// 已存在的 provider 锁定 id（改 id 会导致旧 key 还原匹配失败）
    pub id_locked: bool,
    /// 读进来的原始 JSON（表单没展示的字段原样带回去）。表单是一张视图，
    /// 不是数据模型：thinking / thinking_budget / max_tokens / temperature /
    /// http_headers 这些只可能手改 wem.json 的字段，保存时不能被抹掉
    pub raw: Value,
}

/// 编辑页的字段行（纵向导航的目标）。env_key 不在表单里（进阶用法手改
/// wem.json；表单保存时数据原样透传，不会被抹掉）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldRow {
    Id,
    Name,
    Protocol,
    BaseUrl,
    ApiKey,
    /// 模型行：id
    Model(usize),
    /// 模型的五项能力各占一行（image 是开关，其余文本）——
    /// 协议里 capabilities 五项必填，缺哪项都要能就地补
    ModelCtx(usize),
    ModelMaxOut(usize),
    ModelImage(usize),
    ModelLevels(usize),
    ModelCost(usize),
    ModelToolUpdates(usize),
    AddModel,
}

impl FieldRow {
    /// 这一行编辑的是哪个模型（不是模型行就是 None）
    pub(super) fn model_index(&self) -> Option<usize> {
        match self {
            Self::Model(i)
            | Self::ModelCtx(i)
            | Self::ModelMaxOut(i)
            | Self::ModelImage(i)
            | Self::ModelLevels(i)
            | Self::ModelCost(i)
            | Self::ModelToolUpdates(i) => Some(*i),
            _ => None,
        }
    }

    pub(super) fn next(&self, model_count: usize) -> FieldRow {
        match self {
            Self::Id => Self::Name,
            Self::Name => Self::Protocol,
            Self::Protocol => Self::BaseUrl,
            Self::BaseUrl => Self::ApiKey,
            Self::ApiKey => {
                if model_count > 0 {
                    Self::Model(0)
                } else {
                    Self::AddModel
                }
            }
            Self::Model(i) => Self::ModelCtx(*i),
            Self::ModelCtx(i) => Self::ModelMaxOut(*i),
            Self::ModelMaxOut(i) => Self::ModelImage(*i),
            Self::ModelImage(i) => Self::ModelLevels(*i),
            Self::ModelLevels(i) => Self::ModelCost(*i),
            Self::ModelCost(i) => Self::ModelToolUpdates(*i),
            Self::ModelToolUpdates(i) => {
                if i + 1 < model_count {
                    Self::Model(i + 1)
                } else {
                    Self::AddModel
                }
            }
            Self::AddModel => Self::AddModel,
        }
    }

    pub(super) fn prev(&self, model_count: usize) -> FieldRow {
        match self {
            Self::Id => Self::Id,
            Self::Name => Self::Id,
            Self::Protocol => Self::Name,
            Self::BaseUrl => Self::Protocol,
            Self::ApiKey => Self::BaseUrl,
            Self::Model(i) => {
                if *i == 0 {
                    Self::ApiKey
                } else {
                    Self::ModelToolUpdates(i - 1)
                }
            }
            Self::ModelCtx(i) => Self::Model(*i),
            Self::ModelMaxOut(i) => Self::ModelCtx(*i),
            Self::ModelImage(i) => Self::ModelMaxOut(*i),
            Self::ModelLevels(i) => Self::ModelImage(*i),
            Self::ModelCost(i) => Self::ModelLevels(*i),
            Self::ModelToolUpdates(i) => Self::ModelCost(*i),
            Self::AddModel => {
                if model_count > 0 {
                    Self::ModelToolUpdates(model_count - 1)
                } else {
                    Self::ApiKey
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_row_navigation_covers_all_rows() {
        // 无模型：ApiKey → AddModel；有模型：ApiKey → Model(0) → 六项能力 → Model(1) → …
        assert_eq!(FieldRow::ApiKey.next(0), FieldRow::AddModel);
        assert_eq!(FieldRow::ApiKey.next(2), FieldRow::Model(0));
        // 每个模型占七个导航位：id + 六项能力，走完接下一个模型
        assert_eq!(FieldRow::Model(0).next(2), FieldRow::ModelCtx(0));
        assert_eq!(FieldRow::ModelCtx(0).next(2), FieldRow::ModelMaxOut(0));
        assert_eq!(FieldRow::ModelMaxOut(0).next(2), FieldRow::ModelImage(0));
        assert_eq!(FieldRow::ModelImage(0).next(2), FieldRow::ModelLevels(0));
        assert_eq!(FieldRow::ModelLevels(0).next(2), FieldRow::ModelCost(0));
        assert_eq!(
            FieldRow::ModelCost(0).next(2),
            FieldRow::ModelToolUpdates(0)
        );
        assert_eq!(FieldRow::ModelToolUpdates(0).next(2), FieldRow::Model(1));
        assert_eq!(FieldRow::ModelToolUpdates(1).next(2), FieldRow::AddModel);
        assert_eq!(FieldRow::Model(0).prev(2), FieldRow::ApiKey);
        assert_eq!(FieldRow::Model(1).prev(2), FieldRow::ModelToolUpdates(0));
        assert_eq!(FieldRow::ModelCtx(0).prev(2), FieldRow::Model(0));
        assert_eq!(
            FieldRow::ModelToolUpdates(0).prev(2),
            FieldRow::ModelCost(0)
        );
        assert_eq!(FieldRow::ModelLevels(0).prev(2), FieldRow::ModelImage(0));
        assert_eq!(FieldRow::ModelImage(0).prev(2), FieldRow::ModelMaxOut(0));
        // AddModel 的上一行依赖模型数（无模型时回 ApiKey）
        assert_eq!(FieldRow::AddModel.prev(2), FieldRow::ModelToolUpdates(1));
        assert_eq!(FieldRow::AddModel.prev(0), FieldRow::ApiKey);
    }
}
