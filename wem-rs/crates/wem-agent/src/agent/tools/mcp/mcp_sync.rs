//! 对齐方案：现在连着哪些、配置要哪些 → 要断开/要新建/配置自身有错
//!
//! 只由两份配置推出，不碰连接、不碰注册表。

use std::collections::HashSet;

use super::mcp_server_config::McpServerConfig;

/// 对齐方案。只由两个事实推出，不碰连接：现在连着哪些、配置要哪些
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SyncPlan {
    /// 要断开的：配置里删掉的，或配置变了的（后者随后按新配置重连）
    pub(super) remove: Vec<String>,
    /// 要新建连接的：新加的，或配置变了的
    pub(super) connect: Vec<McpServerConfig>,
    /// 配置自身有问题、对齐不了的
    pub(super) failures: Vec<(String, String)>,
}

pub(super) fn plan_sync(current: &[McpServerConfig], desired: &[McpServerConfig]) -> SyncPlan {
    // 同名出现多次的配置没法判断该连哪一份：已有的断开，新的不连，报给调用方
    let mut duplicated = HashSet::new();
    let mut seen = HashSet::new();
    for config in desired {
        if !seen.insert(config.name.as_str()) {
            duplicated.insert(config.name.as_str());
        }
    }

    let mut plan = SyncPlan::default();
    for config in current {
        let unchanged = desired.iter().any(|wanted| wanted == config);
        if !unchanged || duplicated.contains(config.name.as_str()) {
            plan.remove.push(config.name.clone());
        }
    }
    for config in desired {
        if duplicated.contains(config.name.as_str()) {
            continue;
        }
        let unchanged = current.iter().any(|installed| installed == config);
        if !unchanged {
            plan.connect.push(config.clone());
        }
    }
    for name in duplicated {
        plan.failures
            .push((name.to_string(), "配置里同名出现多次".to_string()));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(name: &str, args: &[&str]) -> McpServerConfig {
        McpServerConfig {
            name: name.to_string(),
            command: "run-mcp".to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
        }
    }

    #[test]
    fn unchanged_servers_are_left_alone() {
        let a = config("a", &["--x"]);
        assert_eq!(
            plan_sync(std::slice::from_ref(&a), std::slice::from_ref(&a)),
            SyncPlan::default()
        );
    }

    #[test]
    fn changed_server_is_reconnected_with_the_new_config() {
        let old = config("a", &["--old"]);
        let new = config("a", &["--new"]);
        let plan = plan_sync(std::slice::from_ref(&old), std::slice::from_ref(&new));
        assert_eq!(plan.remove, vec!["a".to_string()]);
        assert_eq!(plan.connect, vec![new]);
        assert!(plan.failures.is_empty());
    }

    #[test]
    fn added_and_removed_servers_follow_the_config() {
        let a = config("a", &[]);
        let b = config("b", &[]);
        let plan = plan_sync(&[a], std::slice::from_ref(&b));
        assert_eq!(plan.remove, vec!["a".to_string()]);
        assert_eq!(plan.connect, vec![b]);
    }

    #[test]
    fn duplicated_names_are_reported_and_never_connected() {
        let a = config("a", &[]);
        let copy = a.clone();
        let plan = plan_sync(&[copy], &[a.clone(), a]);
        assert_eq!(plan.remove, vec!["a".to_string()]);
        assert!(plan.connect.is_empty());
        assert_eq!(
            plan.failures,
            vec![("a".to_string(), "配置里同名出现多次".to_string())]
        );
    }
}
