mod artifact;
mod image;
mod lines;
mod tool;

// 工具本体只在别处的测试里直接驱动（守卫走账的用例），注册入口之外不转出
#[cfg(test)]
pub(crate) use tool::FileRead;
pub(crate) use tool::register;
