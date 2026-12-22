//! Shell facts — 提供给权限引擎的命令事实。

use super::shell_args::{ShellInvocation, parse_invocation};

pub(crate) fn command_target(args: &serde_json::Value) -> Option<String> {
    let invocation = parse_invocation(args.clone()).ok()?;
    let ShellInvocation::Start { command, .. } = invocation;
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_target_is_the_command() {
        let target = command_target(&serde_json::json!({
            "command": "git push",
            "description": "push"
        }));
        assert_eq!(target.as_deref(), Some("git push"));
    }
}
