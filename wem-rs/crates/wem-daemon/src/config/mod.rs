//! 配置这条链：wem.json 的读写与原子落盘、构建与应用落盘的先后、落盘前的取值
//! 校验与打码判定、文件形状到内核词汇的翻译、用户设置持久化、热重载。

pub(crate) mod commit;
pub(crate) mod file;
pub(crate) mod hot_reload;
pub(crate) mod translate;
pub(crate) mod user_settings;
pub(crate) mod validate;
