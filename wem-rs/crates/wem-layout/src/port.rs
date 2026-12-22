//! 连接端口的约定：这台机器上 daemon 监听哪个口，客户端连哪个口
//!
//! 端口不是报文的一部分，是「这台机器怎么摆」的一种，与数据根同一类。

use super::paths::is_dev;

/// 生产默认端口（对外文档口径不变）。改端口需要 daemon 和客户端同时改：
/// daemon 侧在 wem daemon --port 参数，客户端侧在 WEM_PORT 环境变量
pub const DEFAULT_PORT: u16 = 6809;

/// 开发构建与生产构建的端口差。前端手抄这条规则时要的是这两个数（一个基数、一个偏移），
/// 所以它也是生成的：见本 crate 的 bin/gen-layout-ts
pub const DEV_PORT_OFFSET: u16 = 1;

/// 当前构建的默认端口：生产 = DEFAULT_PORT，开发构建偏移一档——开发机上
/// dev daemon 和正式安装的 prod daemon 常常同时在跑，错开端口互不误连
/// （dev 探活连上旧 prod daemon 是最难排查的一类错乱）。WEM_PORT 仍然覆盖一切
pub fn default_port() -> u16 {
    if is_dev() {
        DEFAULT_PORT + DEV_PORT_OFFSET
    } else {
        DEFAULT_PORT
    }
}

/// daemon 的 WebSocket 路径。客户端的连接地址与 daemon 的路由都用这一份，
/// 不在两边各写一个 "/ws"
pub const WS_PATH: &str = "/ws";

/// 连本机 daemon 的地址：主机与端口 + 那条路径
pub fn ws_url(host: &str, port: u16) -> String {
    format!("ws://{host}:{port}{WS_PATH}")
}
